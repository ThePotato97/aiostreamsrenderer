use crate::Document;

/// Selectors that don't parse match nothing.
impl Document {
    pub fn matches(&self, number: u32, selector: &str) -> bool {
        self.id(number)
            .is_some_and(|id| self.doc.matches_selector(id, selector).unwrap_or(false))
    }

    pub fn closest(&self, number: u32, selector: &str) -> Option<u32> {
        self.number(self.doc.closest(self.id(number)?, selector).ok()?)
    }

    /// The first match in a node, or in the whole page.
    pub fn query(&self, within: Option<u32>, selector: &str) -> Option<u32> {
        let found = match within {
            Some(number) => self.doc.query_selector_in(self.id(number)?, selector),
            None => self.doc.query_selector(selector),
        };
        self.number(found.ok()?)
    }

    pub fn query_all(&self, within: Option<u32>, selector: &str) -> Vec<u32> {
        let found = match within.map(|number| self.id(number)) {
            Some(Some(id)) => self.doc.query_selector_all_in(id, selector),
            Some(None) => return Vec::new(),
            None => self.doc.query_selector_all(selector),
        };
        let found = found.unwrap_or_default();
        found
            .into_iter()
            .filter_map(|id| self.number(Some(id)))
            .collect()
    }

    pub fn at_point(&mut self, x: f32, y: f32) -> Option<u32> {
        self.settle_motions();
        self.number(self.doc.element_from_point(x, y))
    }
}
