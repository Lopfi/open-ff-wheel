//! Profiles: named settings files (per game) plus import/export.

use std::path::PathBuf;

use eframe::egui::{self, Color32, RichText};

use super::{App, Level};
use crate::profiles::{self as store, ProfileStore};
use crate::worker::Op;

/// Deferred state change (closures run after the UI borrows end).
type Action = Box<dyn FnOnce(&mut App)>;

pub(super) struct ProfilesUi {
    store: Option<ProfileStore>,
    names: Vec<String>,
    selected: Option<String>,
    new_name: String,
    note: String,
    listed: bool,
}

impl ProfilesUi {
    pub fn new(dir: Option<PathBuf>) -> Self {
        Self {
            store: dir
                .or_else(ProfileStore::default_dir)
                .map(ProfileStore::new),
            names: Vec::new(),
            selected: None,
            new_name: String::new(),
            note: String::new(),
            listed: false,
        }
    }
}

impl App {
    fn refresh_profiles(&mut self) {
        let Some(st) = &self.profiles.store else {
            return;
        };
        match st.list() {
            Ok(n) => self.profiles.names = n,
            Err(e) => self.push_log(Level::Error, format!("listing profiles: {e:#}")),
        }
        self.profiles.listed = true;
    }

    pub(super) fn profiles_tab(&mut self, ui: &mut egui::Ui) {
        ui.heading("Profiles");
        if !self.profiles.listed {
            self.refresh_profiles();
        }
        let Some(st) = self.profiles.store.clone() else {
            ui.colored_label(
                Color32::RED,
                "No config directory available on this system; use Import/Export.",
            );
            return;
        };
        ui.label(format!(
            "Profiles are stored as JSON in {}",
            st.dir().display()
        ));
        ui.weak("Create one per game or car. Loading puts it into the Wheel settings editor; Apply sends it.");
        ui.add_space(6.0);

        let mut action: Option<Action> = None;
        ui.columns(2, |cols| {
            let ui = &mut cols[0];
            ui.horizontal(|ui| {
                ui.label(RichText::new("Saved profiles").strong());
                if ui.small_button("⟳").clicked() {
                    action = Some(Box::new(|a: &mut App| a.refresh_profiles()));
                }
            });
            egui::ScrollArea::vertical()
                .id_salt("plist")
                .max_height(300.0)
                .show(ui, |ui| {
                    if self.profiles.names.is_empty() {
                        ui.weak("none yet");
                    }
                    for n in &self.profiles.names {
                        let sel = self.profiles.selected.as_ref() == Some(n);
                        if ui.selectable_label(sel, n).clicked() {
                            self.profiles.selected = Some(n.clone());
                            self.profiles.new_name = n.clone();
                        }
                    }
                });
            let sel = self.profiles.selected.clone();
            ui.horizontal(|ui| {
                if ui
                    .add_enabled(sel.is_some(), egui::Button::new("Load into editor"))
                    .clicked()
                {
                    let (st, n) = (st.clone(), sel.clone().unwrap_or_default());
                    action = Some(Box::new(move |a: &mut App| {
                        a.load_profile(st.load(&n), &n, false)
                    }));
                }
                if ui
                    .add_enabled(
                        sel.is_some() && self.connected(),
                        egui::Button::new("Load & apply"),
                    )
                    .clicked()
                {
                    let (st, n) = (st.clone(), sel.clone().unwrap_or_default());
                    action = Some(Box::new(move |a: &mut App| {
                        a.load_profile(st.load(&n), &n, true)
                    }));
                }
                if ui
                    .add_enabled(sel.is_some(), egui::Button::new("Delete"))
                    .clicked()
                {
                    let (st, n) = (st.clone(), sel.clone().unwrap_or_default());
                    action = Some(Box::new(move |a: &mut App| {
                        match st.delete(&n) {
                            Ok(()) => a.info(format!("deleted profile {n}")),
                            Err(e) => a.push_log(Level::Error, format!("{e:#}")),
                        }
                        a.profiles.selected = None;
                        a.refresh_profiles();
                    }));
                }
            });

            let ui = &mut cols[1];
            ui.label(RichText::new("Save editor settings as profile").strong());
            egui::Grid::new("psave").num_columns(2).show(ui, |ui| {
                ui.label("Name");
                ui.text_edit_singleline(&mut self.profiles.new_name);
                ui.end_row();
                ui.label("Note");
                ui.text_edit_singleline(&mut self.profiles.note);
                ui.end_row();
            });
            let name_ok = store::check_name(&self.profiles.new_name);
            let valid = self.draft.validate();
            if let Err(e) = &valid {
                ui.colored_label(Color32::RED, format!("Editor settings invalid: {e}"));
            }
            let exists = self
                .profiles
                .names
                .iter()
                .any(|n| n == self.profiles.new_name.trim());
            let label = if exists { "Overwrite" } else { "Save" };
            if ui
                .add_enabled(name_ok.is_ok() && valid.is_ok(), egui::Button::new(label))
                .on_hover_text(
                    "Saves the Wheel settings editor contents (including unapplied edits)",
                )
                .clicked()
            {
                let (st, n, note, s) = (
                    st.clone(),
                    self.profiles.new_name.trim().to_owned(),
                    self.profiles.note.clone(),
                    self.draft,
                );
                action = Some(Box::new(move |a: &mut App| {
                    match st.save(&n, &s, &note) {
                        Ok(()) => a.push_log(Level::Ok, format!("saved profile {n}")),
                        Err(e) => a.push_log(Level::Error, format!("{e:#}")),
                    }
                    a.profiles.selected = Some(n);
                    a.refresh_profiles();
                }));
            }
            ui.add_space(10.0);
            ui.label(RichText::new("Files").strong());
            ui.horizontal(|ui| {
                if ui.button("Import…").clicked() {
                    if let Some(p) = rfd::FileDialog::new()
                        .add_filter("JSON", &["json"])
                        .pick_file()
                    {
                        action = Some(Box::new(move |a: &mut App| {
                            let name = p.display().to_string();
                            a.load_profile(store::load_file(&p), &name, false)
                        }));
                    }
                }
                if ui
                    .add_enabled(valid.is_ok(), egui::Button::new("Export…"))
                    .clicked()
                {
                    if let Some(p) = rfd::FileDialog::new()
                        .add_filter("JSON", &["json"])
                        .set_file_name("wheel-profile.json")
                        .save_file()
                    {
                        let (s, note) = (self.draft, self.profiles.note.clone());
                        action = Some(Box::new(move |a: &mut App| {
                            match store::save_file(&p, &s, &note) {
                                Ok(()) => {
                                    a.push_log(Level::Ok, format!("exported {}", p.display()))
                                }
                                Err(e) => a.push_log(Level::Error, format!("{e:#}")),
                            }
                        }));
                    }
                }
            });
        });
        if let Some(f) = action {
            f(self);
        }
    }

    fn load_profile(&mut self, r: anyhow::Result<store::ProfileFile>, name: &str, apply: bool) {
        match r {
            Ok(p) => {
                let mut s = p.settings;
                // Calibration results belong to the hardware, not the profile.
                if let Some(d) = self.device_settings {
                    s.motor = d.motor;
                }
                self.draft = s;
                self.profiles.note = p.note;
                if apply {
                    self.apply_error = None;
                    self.op(Op::SetSettings(s));
                }
                self.push_log(
                    Level::Ok,
                    format!(
                        "loaded profile {name}{}",
                        if apply {
                            " and applied it"
                        } else {
                            " into the editor"
                        }
                    ),
                );
            }
            Err(e) => self.push_log(Level::Error, format!("loading {name}: {e:#}")),
        }
    }
}
