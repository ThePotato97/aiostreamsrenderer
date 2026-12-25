use crate::Document;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Phase {
    Down,
    Move,
    Up,
    Cancel,
    Leave,
}

impl Phase {
    /// By its place among them, a leave past their end.
    pub fn nth(place: i32) -> Self {
        match place {
            0 => Self::Down,
            1 => Self::Move,
            2 => Self::Up,
            3 => Self::Cancel,
            _ => Self::Leave,
        }
    }
}

impl Document {
    /// A mouse or pen at a place in CSS pixels of the window.
    pub fn point(&mut self, phase: Phase, x: f32, y: f32) -> Option<u32> {
        self.settle_motions();
        let scroll = self.doc.viewport_scroll();
        let (on_page_x, on_page_y) = (x + scroll.x as f32, y + scroll.y as f32);
        let changed = match phase {
            Phase::Down => {
                let hovered = self.doc.set_hover_to(on_page_x, on_page_y);
                hovered | self.doc.active_node()
            }
            Phase::Move => self.doc.set_hover_to(on_page_x, on_page_y),
            Phase::Up => self.doc.unactive_node(),
            Phase::Cancel | Phase::Leave => self.doc.unactive_node() | self.doc.clear_hover(),
        };
        if changed {
            self.is_settled = false;
        }
        self.at_point(x, y)
    }

    /// What a finger presses keeps `:hover` wherever the page moves it, until another is pressed.
    pub fn press_at(&mut self, x: f32, y: f32) {
        self.settle_motions();
        let scroll = self.doc.viewport_scroll();
        let hovered = self
            .doc
            .set_hover_to(x + scroll.x as f32, y + scroll.y as f32);
        self.doc.forget_pointer_position();
        if hovered | self.doc.active_node() {
            self.is_settled = false;
        }
    }

    pub fn unpress(&mut self) {
        if self.doc.unactive_node() {
            self.is_settled = false;
        }
    }
}
