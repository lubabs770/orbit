//! Themes (filled in by Task 6).

#[derive(Debug, Clone, Default)]
pub struct Theme {
    pub name: String,
}

impl Theme {
    pub fn terminal(_palette: Option<()>) -> Self {
        Theme {
            name: "terminal".into(),
        }
    }
}
