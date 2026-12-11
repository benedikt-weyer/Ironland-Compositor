//! The draggable monitor arrangement on the Monitors page: every connected
//! monitor drawn to scale, which can be dragged to a new place. Dropping one
//! snaps it to the edges of the others and reports its new logical position.

use iced::{
    Color, Pixels, Point, Rectangle, Renderer, Size, Theme, Vector,
    alignment::Vertical,
    mouse,
    widget::canvas::{self, Action, Event, Frame, Geometry, Path, Stroke},
    widget::text::Alignment,
};

use crate::monitors::{LogicalRect, Message};

const PADDING: f32 = 20.0;
const SNAP_DISTANCE: f32 = 12.0;

pub struct Diagram {
    tiles: Vec<(String, LogicalRect)>,
}

#[derive(Debug, Default)]
pub struct DragState {
    drag: Option<Drag>,
}

#[derive(Debug, Clone, Copy)]
struct Drag {
    index: usize,
    /// Where in the tile it was grabbed.
    grab: Vector,
    /// The tile's top-left corner now, in canvas pixels.
    top_left: Point,
}

/// The mapping between logical desktop pixels and canvas pixels: the whole
/// arrangement scaled to fit the canvas and centered in it.
struct Fit {
    scale: f32,
    origin: Point,
    min_x: i32,
    min_y: i32,
}

impl Fit {
    fn new(tiles: &[(String, LogicalRect)], size: Size) -> Fit {
        let min_x = tiles.iter().map(|(_, r)| r.x).min().unwrap_or(0);
        let min_y = tiles.iter().map(|(_, r)| r.y).min().unwrap_or(0);
        let max_x = tiles.iter().map(|(_, r)| r.x + r.width).max().unwrap_or(1);
        let max_y = tiles.iter().map(|(_, r)| r.y + r.height).max().unwrap_or(1);
        let span_w = (max_x - min_x).max(1) as f32;
        let span_h = (max_y - min_y).max(1) as f32;
        let avail_w = (size.width - 2.0 * PADDING).max(1.0);
        let avail_h = (size.height - 2.0 * PADDING).max(1.0);
        let scale = (avail_w / span_w).min(avail_h / span_h);
        Fit {
            scale,
            origin: Point::new(
                PADDING + (avail_w - span_w * scale) / 2.0,
                PADDING + (avail_h - span_h * scale) / 2.0,
            ),
            min_x,
            min_y,
        }
    }

    fn to_canvas(&self, rect: &LogicalRect) -> Rectangle {
        Rectangle {
            x: self.origin.x + (rect.x - self.min_x) as f32 * self.scale,
            y: self.origin.y + (rect.y - self.min_y) as f32 * self.scale,
            width: rect.width as f32 * self.scale,
            height: rect.height as f32 * self.scale,
        }
    }

    fn to_logical(&self, point: Point) -> (i32, i32) {
        (
            ((point.x - self.origin.x) / self.scale).round() as i32 + self.min_x,
            ((point.y - self.origin.y) / self.scale).round() as i32 + self.min_y,
        )
    }
}

/// Moves a tile at `top_left` (of `size`) onto the nearest edge or corner
/// alignment with one of `others` within [`SNAP_DISTANCE`], per axis.
pub fn snap(top_left: Point, size: Size, others: &[Rectangle]) -> Point {
    let mut best = top_left;
    let mut distance_x = SNAP_DISTANCE + 1.0;
    let mut distance_y = SNAP_DISTANCE + 1.0;
    for other in others {
        let xs = [
            other.x,
            other.x + other.width,
            other.x - size.width,
            other.x + other.width - size.width,
        ];
        let ys = [
            other.y,
            other.y + other.height,
            other.y - size.height,
            other.y + other.height - size.height,
        ];
        for x in xs {
            let distance = (top_left.x - x).abs();
            if distance <= SNAP_DISTANCE && distance < distance_x {
                (best.x, distance_x) = (x, distance);
            }
        }
        for y in ys {
            let distance = (top_left.y - y).abs();
            if distance <= SNAP_DISTANCE && distance < distance_y {
                (best.y, distance_y) = (y, distance);
            }
        }
    }
    best
}

impl Diagram {
    pub fn new(tiles: Vec<(String, LogicalRect)>) -> Diagram {
        Diagram { tiles }
    }

    fn tile_at(&self, fit: &Fit, point: Point) -> Option<usize> {
        (0..self.tiles.len())
            .rev()
            .find(|&i| fit.to_canvas(&self.tiles[i].1).contains(point))
    }
}

fn relative(cursor: mouse::Cursor, bounds: Rectangle) -> Option<Point> {
    cursor
        .position()
        .map(|p| Point::new(p.x - bounds.x, p.y - bounds.y))
}

impl canvas::Program<Message> for Diagram {
    type State = DragState;

    fn update(
        &self,
        state: &mut DragState,
        event: &Event,
        bounds: Rectangle,
        cursor: mouse::Cursor,
    ) -> Option<Action<Message>> {
        let fit = Fit::new(&self.tiles, bounds.size());
        match event {
            Event::Mouse(mouse::Event::ButtonPressed(mouse::Button::Left)) => {
                let point = cursor.position_in(bounds)?;
                let index = self.tile_at(&fit, point)?;
                let rect = fit.to_canvas(&self.tiles[index].1);
                state.drag = Some(Drag {
                    index,
                    grab: point - rect.position(),
                    top_left: rect.position(),
                });
                Some(Action::capture())
            }
            Event::Mouse(mouse::Event::CursorMoved { .. }) => {
                let drag = state.drag.as_mut()?;
                let point = relative(cursor, bounds)?;
                let size = fit.to_canvas(&self.tiles[drag.index].1).size();
                let top_left = point - drag.grab;
                drag.top_left = Point::new(
                    top_left.x.clamp(0.0, (bounds.width - size.width).max(0.0)),
                    top_left
                        .y
                        .clamp(0.0, (bounds.height - size.height).max(0.0)),
                );
                Some(Action::request_redraw().and_capture())
            }
            Event::Mouse(mouse::Event::ButtonReleased(mouse::Button::Left)) => {
                let drag = state.drag.take()?;
                let size = fit.to_canvas(&self.tiles[drag.index].1).size();
                let others: Vec<Rectangle> = self
                    .tiles
                    .iter()
                    .enumerate()
                    .filter(|(i, _)| *i != drag.index)
                    .map(|(_, (_, rect))| fit.to_canvas(rect))
                    .collect();
                let (x, y) = fit.to_logical(snap(drag.top_left, size, &others));
                Some(
                    Action::publish(Message::Dropped {
                        name: self.tiles[drag.index].0.clone(),
                        x,
                        y,
                    })
                    .and_capture(),
                )
            }
            _ => None,
        }
    }

    fn draw(
        &self,
        state: &DragState,
        renderer: &Renderer,
        theme: &Theme,
        bounds: Rectangle,
        _cursor: mouse::Cursor,
    ) -> Vec<Geometry> {
        let palette = theme.extended_palette();
        let fit = Fit::new(&self.tiles, bounds.size());
        let mut frame = Frame::new(renderer, bounds.size());

        frame.fill(
            &Path::rounded_rectangle(Point::ORIGIN, bounds.size(), 8.0.into()),
            palette.background.weak.color,
        );

        // The dragged tile is drawn last, so it stays on top.
        let mut order: Vec<usize> = (0..self.tiles.len()).collect();
        if let Some(drag) = state.drag {
            order.retain(|&i| i != drag.index);
            order.push(drag.index);
        }
        for index in order {
            let (name, rect) = &self.tiles[index];
            let mut area = fit.to_canvas(rect);
            let dragging = state.drag.filter(|d| d.index == index);
            if let Some(drag) = dragging {
                area.x = drag.top_left.x;
                area.y = drag.top_left.y;
            }
            let fill = if dragging.is_some() {
                palette.primary.strong.color
            } else {
                palette.primary.base.color
            };
            let tile = Path::rounded_rectangle(area.position(), area.size(), 6.0.into());
            frame.fill(&tile, fill);
            frame.stroke(
                &tile,
                Stroke::default().with_width(2.0).with_color(Color {
                    a: 0.7,
                    ..Color::WHITE
                }),
            );
            let center = area.center();
            let label = |content: String, dy: f32, size: f32| canvas::Text {
                content,
                position: Point::new(center.x, center.y + dy),
                color: palette.primary.base.text,
                size: Pixels(size),
                align_x: Alignment::Center,
                align_y: Vertical::Center,
                max_width: area.width - 8.0,
                ..canvas::Text::default()
            };
            frame.fill_text(label(name.clone(), -9.0, 15.0));
            frame.fill_text(label(format!("{}×{}", rect.width, rect.height), 10.0, 12.0));
        }

        vec![frame.into_geometry()]
    }

    fn mouse_interaction(
        &self,
        state: &DragState,
        bounds: Rectangle,
        cursor: mouse::Cursor,
    ) -> mouse::Interaction {
        if state.drag.is_some() {
            return mouse::Interaction::Grabbing;
        }
        let fit = Fit::new(&self.tiles, bounds.size());
        match cursor.position_in(bounds) {
            Some(point) if self.tile_at(&fit, point).is_some() => mouse::Interaction::Grab,
            _ => mouse::Interaction::default(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn snaps_to_a_nearby_edge_on_each_axis() {
        let other = Rectangle::new(Point::new(100.0, 50.0), Size::new(200.0, 100.0));
        let size = Size::new(80.0, 40.0);
        // 5 px right of the other's right edge, 4 px below its top.
        let snapped = snap(Point::new(305.0, 54.0), size, &[other]);
        assert_eq!(snapped, Point::new(300.0, 50.0));
        // Too far to snap.
        let free = Point::new(340.0, 200.0);
        assert_eq!(snap(free, size, &[other]), free);
    }

    #[test]
    fn logical_positions_survive_the_trip_through_the_canvas() {
        let tiles = vec![
            (
                "A".to_string(),
                LogicalRect {
                    x: 0,
                    y: 0,
                    width: 1920,
                    height: 1080,
                },
            ),
            (
                "B".to_string(),
                LogicalRect {
                    x: 1920,
                    y: 0,
                    width: 1280,
                    height: 1024,
                },
            ),
        ];
        let fit = Fit::new(&tiles, Size::new(720.0, 280.0));
        let b = fit.to_canvas(&tiles[1].1);
        assert_eq!(fit.to_logical(b.position()), (1920, 0));
        // Everything fits inside the padding.
        assert!(b.x + b.width <= 720.0 - PADDING + 0.01);
    }
}
