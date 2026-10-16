//! Features that are shown in the UI before they exist, each marked with
//! the milestone that brings it (the Roadmap in the README lists them).

/// A feature scheduled for a later milestone.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Planned {
    pub milestone: u8,
    /// What the milestone is about, for the hover text.
    pub topic: &'static str,
}

pub const PRINTING: Planned = Planned {
    milestone: 2,
    topic: "Printing",
};
pub const TEMPLATES: Planned = Planned {
    milestone: 3,
    topic: "Templates and custom stamps",
};
pub const SMART_TOOLS: Planned = Planned {
    milestone: 4,
    topic: "Smart tools",
};
pub const CLOUD: Planned = Planned {
    milestone: 5,
    topic: "Cloud import and more platforms",
};

/// The planned feature a milestone number stands for.
pub fn by_milestone(m: u8) -> Planned {
    [PRINTING, TEMPLATES, SMART_TOOLS, CLOUD]
        .into_iter()
        .find(|p| p.milestone == m)
        .unwrap_or(Planned {
            milestone: m,
            topic: "A later release",
        })
}

impl Planned {
    /// `name` marked with the milestone: "Print… (Milestone 2)".
    pub fn label(&self, name: &str) -> String {
        format!("{name} (Milestone {})", self.milestone)
    }

    pub fn hover(&self) -> String {
        format!("Coming in Milestone {}: {}.", self.milestone, self.topic)
    }

    /// A disabled menu entry for the feature, with its shortcut (if any)
    /// already reserved.
    pub fn menu_item(&self, ui: &mut egui::Ui, name: &str, shortcut: &str) -> egui::Response {
        ui.add_enabled(
            false,
            egui::Button::new(self.label(name)).shortcut_text(shortcut.to_owned()),
        )
        .on_disabled_hover_text(self.hover())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn labels_name_the_milestone() {
        assert_eq!(PRINTING.label("Print…"), "Print… (Milestone 2)");
        assert_eq!(PRINTING.hover(), "Coming in Milestone 2: Printing.");
        assert_eq!(by_milestone(4), SMART_TOOLS);
    }
}
