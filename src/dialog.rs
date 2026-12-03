//! One look for every dialog: a title with a line under it, the message, and
//! a row of buttons at the bottom right, the main one last and highlighted.
//! Enter presses the main button (unless it's a risky one), Esc cancels.
use crate::theme;
use eframe::egui::{
    self, Align, Color32, CornerRadius, FontId, Frame, Key, Layout, Margin, RichText, Stroke, Ui,
    Vec2,
};

/// What a button does, which decides how it looks.
#[derive(Clone, Copy, PartialEq)]
pub enum Kind {
    /// The action the dialog is for (Print, OK): filled with the accent colour.
    Main,
    /// Something is lost if it's pressed (Quit without saving): red text.
    Danger,
    /// Closes the dialog without doing anything (also Esc).
    Cancel,
}

struct Button {
    label: String,
    kind: Kind,
    enabled: bool,
}

pub struct Dialog {
    id: &'static str,
    title: String,
    width: f32,
    buttons: Vec<Button>,
    /// Shown at the bottom left, with a spinner while `busy`.
    note: Option<String>,
    busy: bool,
    /// Enter doesn't press the main button.
    no_enter: bool,
}

/// Text of a destructive choice (Quit without saving): red, but not filled,
/// so it never outweighs the safe main button beside it. 4.5:1 on dark dialogs.
const DANGER: Color32 = Color32::from_rgb(240, 112, 96);

impl Dialog {
    pub fn new(id: &'static str, title: impl Into<String>, width: f32) -> Self {
        Self {
            id,
            title: title.into(),
            width,
            buttons: Vec::new(),
            note: None,
            busy: false,
            no_enter: false,
        }
    }

    /// Add a button. Buttons are laid out left to right in the order added,
    /// so add the main one last.
    pub fn button(self, label: impl Into<String>, kind: Kind) -> Self {
        self.button_if(label, kind, true)
    }

    /// A button that can be greyed out.
    pub fn button_if(mut self, label: impl Into<String>, kind: Kind, enabled: bool) -> Self {
        self.buttons.push(Button {
            label: label.into(),
            kind,
            enabled,
        });
        self
    }

    /// Small text at the bottom left (e.g. the version, or print progress).
    pub fn note(mut self, note: impl Into<String>) -> Self {
        self.note = Some(note.into());
        self
    }

    /// Enter doesn't press the main button (it has to be clicked).
    pub fn no_enter(mut self) -> Self {
        self.no_enter = true;
        self
    }

    /// Show a spinner next to the note: something is under way.
    pub fn busy(mut self, busy: bool) -> Self {
        self.busy = busy;
        self
    }

    /// Show the dialog with `body` as its message. Returns the index of the
    /// button pressed this frame (Esc counts as the Cancel button, Enter as
    /// the main one), in the order they were added.
    pub fn show(self, ctx: &egui::Context, body: impl FnOnce(&mut Ui)) -> Option<usize> {
        let visuals = ctx.global_style().visuals.clone();
        let frame = Frame::new()
            .fill(visuals.window_fill)
            .stroke(visuals.window_stroke)
            .corner_radius(visuals.window_corner_radius)
            .shadow(visuals.window_shadow)
            .inner_margin(Margin::same(20));
        let mut pressed = None;
        egui::Modal::new(egui::Id::unique(self.id))
            .frame(frame)
            .backdrop_color(Color32::from_black_alpha(150))
            .show(ctx, |ui| {
                ui.set_width(self.width);
                ui.label(
                    RichText::new(&self.title)
                        .font(FontId::proportional(20.0))
                        .color(visuals.strong_text_color()),
                );
                ui.add_space(8.0);
                ui.separator();
                ui.add_space(10.0);
                // In a small window the message scrolls, so the title and
                // the buttons always stay in view (about 170 points for them,
                // the frame and a little room around the dialog).
                let room = (ctx.content_rect().height() - 170.0).max(120.0);
                egui::ScrollArea::vertical()
                    .max_height(room)
                    .auto_shrink([false, true])
                    .show(ui, body);
                ui.add_space(16.0);
                ui.separator();
                ui.add_space(8.0);
                ui.horizontal(|ui| {
                    if self.busy {
                        ui.spinner();
                    }
                    if let Some(n) = &self.note {
                        ui.weak(n);
                    }
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        // Right to left: the last button added goes on the far right.
                        for (i, b) in self.buttons.iter().enumerate().rev() {
                            if ui
                                .add_enabled(b.enabled, button(b.label.clone(), b.kind))
                                .clicked()
                            {
                                pressed = Some(i);
                            }
                        }
                    });
                });
            });
        if pressed.is_some() {
            return pressed;
        }
        // Keys: not while a drop-down list is open (Esc closes that first) or
        // while a number is being typed (Enter finishes that).
        if egui::Popup::is_any_open(ctx) || ctx.egui_wants_keyboard_input() {
            return None;
        }
        let find =
            |pick: &dyn Fn(&Button) -> bool| self.buttons.iter().position(|b| b.enabled && pick(b));
        let (esc, enter) = ctx.input(|i| (i.key_pressed(Key::Escape), i.key_pressed(Key::Enter)));
        if esc {
            // A dialog with a single button (OK, Close) closes with Esc too.
            return find(&|b| b.kind == Kind::Cancel)
                .or_else(|| {
                    (self.buttons.len() == 1 && self.buttons[0].kind != Kind::Danger).then_some(0)
                })
                .filter(|&i| self.buttons[i].enabled);
        }
        if enter && !self.no_enter {
            return find(&|b| b.kind == Kind::Main);
        }
        None
    }
}

/// A button in the dialog look (also used outside dialogs, e.g. Done in Edit).
pub fn button(label: impl Into<String>, kind: Kind) -> egui::Button<'static> {
    let fill = match kind {
        Kind::Main => Some(theme::accent()),
        Kind::Danger => None,
        Kind::Cancel => None,
    };
    let mut text = RichText::new(label.into());
    if kind == Kind::Danger {
        text = text.color(DANGER);
    }
    if let Some(f) = fill {
        text = text.color(text_on(f)).strong();
    }
    let mut button = egui::Button::new(text).min_size(Vec2::new(96.0, 30.0));
    if let Some(f) = fill {
        button = button
            .fill(f)
            .stroke(Stroke::NONE)
            .corner_radius(CornerRadius::same(4));
    }
    button
}

/// Black or white text, whichever reads better on `bg`.
pub fn text_on(bg: Color32) -> Color32 {
    let l = 0.2126 * bg.r() as f32 + 0.7152 * bg.g() as f32 + 0.0722 * bg.b() as f32;
    if l > 140.0 {
        Color32::from_gray(20)
    } else {
        Color32::WHITE
    }
}

/// A section title inside a dialog, with room above it.
pub fn section(ui: &mut Ui, title: &str) {
    ui.add_space(6.0);
    ui.label(RichText::new(title).strong().color(theme::accent()));
    ui.add_space(2.0);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn button_text_stays_readable() {
        // Amber and light accents get dark text; the red and dark accents white.
        assert_eq!(text_on(theme::AMBER), Color32::from_gray(20));
        assert_eq!(text_on(Color32::from_rgb(0xa2, 0x77, 0xff)), Color32::WHITE);
        assert!(crate::theme::contrast(DANGER, Color32::from_gray(44)) >= 4.5);
    }
}
