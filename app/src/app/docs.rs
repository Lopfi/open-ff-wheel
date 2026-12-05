//! Help / Docs screen: the repository's `docs/*.md`, embedded at compile
//! time and rendered with `egui_commonmark`, with a document list, an
//! outline per document and a search box.

use eframe::egui::{self, RichText};
use egui_commonmark::{CommonMarkCache, CommonMarkViewer};
use egui_phosphor::regular as icon;

use super::theme::pal;
use super::widgets::{card, page_header, pill, semibold};
use super::{App, Tab};

/// One embedded document.
pub(super) struct Doc {
    pub file: &'static str,
    pub title: &'static str,
    pub icon: &'static str,
    pub text: &'static str,
}

/// All embedded documents, in display order.
pub(super) const DOCS: [Doc; 7] = [
    Doc {
        file: "user-guide.md",
        title: "User guide",
        icon: icon::BOOK_OPEN,
        text: include_str!("../../../docs/user-guide.md"),
    },
    Doc {
        file: "safety.md",
        title: "Safety",
        icon: icon::WARNING,
        text: include_str!("../../../docs/safety.md"),
    },
    Doc {
        file: "flashing.md",
        title: "Flashing firmware",
        icon: icon::CPU,
        text: include_str!("../../../docs/flashing.md"),
    },
    Doc {
        file: "calibration.md",
        title: "Motor calibration",
        icon: icon::CROSSHAIR,
        text: include_str!("../../../docs/calibration.md"),
    },
    Doc {
        file: "settings-reference.md",
        title: "Settings reference",
        icon: icon::SLIDERS_HORIZONTAL,
        text: include_str!("../../../docs/settings-reference.md"),
    },
    Doc {
        file: "ffb-tuning.md",
        title: "FFB tuning",
        icon: icon::STEERING_WHEEL,
        text: include_str!("../../../docs/ffb-tuning.md"),
    },
    Doc {
        file: "troubleshooting.md",
        title: "Troubleshooting",
        icon: icon::WRENCH,
        text: include_str!("../../../docs/troubleshooting.md"),
    },
];

/// A heading-delimited part of a document.
#[derive(Clone, Debug, PartialEq)]
pub(super) struct Section {
    /// Heading level (1–6); 0 for text before the first heading.
    pub level: u8,
    pub title: String,
    pub range: std::ops::Range<usize>,
}

/// Split markdown at ATX headings (`#` … `######`) outside code fences.
pub(super) fn sections(text: &str) -> Vec<Section> {
    let mut out = Vec::new();
    let mut fence: Option<&str> = None;
    let mut cur = Section {
        level: 0,
        title: String::new(),
        range: 0..0,
    };
    let mut pos = 0;
    for line in text.split_inclusive('\n') {
        let t = line.trim_start();
        if let Some(f) = fence {
            if t.starts_with(f) {
                fence = None;
            }
        } else if t.starts_with("```") || t.starts_with("~~~") {
            fence = Some(&t[..3]);
        } else if let Some((level, title)) = heading(line) {
            cur.range.end = pos;
            if !cur.range.is_empty() {
                out.push(cur);
            }
            cur = Section {
                level,
                title,
                range: pos..pos,
            };
        }
        pos += line.len();
    }
    cur.range.end = pos;
    if !cur.range.is_empty() || cur.level > 0 {
        out.push(cur);
    }
    out
}

fn heading(line: &str) -> Option<(u8, String)> {
    // At most 3 spaces of indentation (CommonMark).
    let t = line.trim_end();
    let lead = t.len() - t.trim_start().len();
    if lead > 3 {
        return None;
    }
    let t = t.trim_start();
    let n = t.bytes().take_while(|&b| b == b'#').count();
    if !(1..=6).contains(&n) {
        return None;
    }
    let rest = &t[n..];
    if !(rest.is_empty() || rest.starts_with(' ') || rest.starts_with('\t')) {
        return None;
    }
    let mut title = rest.trim().trim_end_matches('#').trim_end();
    // `{#custom-id}` attribute.
    if let Some(i) = title.rfind("{#") {
        if title.ends_with('}') {
            title = title[..i].trim_end();
        }
    }
    Some((n as u8, title.to_owned()))
}

/// Index of the first section whose title contains one of `keywords`
/// (case-insensitive).
pub(super) fn find_section(secs: &[Section], keywords: &[&str]) -> Option<usize> {
    keywords.iter().find_map(|k| {
        let k = k.to_lowercase();
        secs.iter()
            .position(|s| s.level > 0 && s.title.to_lowercase().contains(&k))
    })
}

/// Case-insensitive occurrence count.
fn count_matches(hay: &str, needle_lower: &str) -> usize {
    if needle_lower.is_empty() {
        return 0;
    }
    hay.to_lowercase().matches(needle_lower).count()
}

/// Docs screen state.
pub(super) struct DocsUi {
    pub selected: usize,
    query: String,
    cache: CommonMarkCache,
    sections: Vec<Vec<Section>>,
    /// Section to scroll to on the next frame.
    jump: Option<usize>,
}

impl Default for DocsUi {
    fn default() -> Self {
        let mut cache = CommonMarkCache::default();
        for d in &DOCS {
            for prefix in ["", "./", "docs/", "../docs/", "../"] {
                cache.add_link_hook(format!("{prefix}{}", d.file));
            }
        }
        Self {
            selected: 0,
            query: String::new(),
            cache,
            sections: DOCS.iter().map(|d| sections(d.text)).collect(),
            jump: None,
        }
    }
}

impl DocsUi {
    /// Select `file` and scroll to the first section matching `keywords`
    /// (or the top).
    pub fn open(&mut self, file: &str, keywords: &[&str]) {
        if let Some(i) = DOCS.iter().position(|d| d.file == file) {
            self.selected = i;
            self.jump = Some(find_section(&self.sections[i], keywords).unwrap_or(0));
        }
    }

    /// A link to another embedded doc was clicked.
    fn take_link_click(&mut self) -> Option<&'static str> {
        let hit = self
            .cache
            .link_hooks()
            .iter()
            .find(|(_, &v)| v)
            .map(|(k, _)| k.clone())?;
        self.cache.link_hooks_mut().insert(hit.clone(), false);
        DOCS.iter().find(|d| hit.ends_with(d.file)).map(|d| d.file)
    }
}

impl App {
    /// Jump to the docs screen at `file` / the first section matching
    /// `keywords`.
    pub(super) fn open_help(&mut self, file: &str, keywords: &[&str]) {
        self.docs.open(file, keywords);
        self.tab = Tab::Docs;
    }

    pub(super) fn docs_tab(&mut self, ui: &mut egui::Ui) {
        page_header(
            ui,
            icon::BOOK_OPEN,
            "Help & documentation",
            "Guides bundled with this version of the app",
            None,
        );
        let p = pal(ui);
        let height = ui.available_height();
        let docs = &mut self.docs;
        let mut open: Option<(usize, Option<usize>)> = None;

        ui.horizontal_top(|ui| {
            // Left: search + document list / outline.
            ui.vertical(|ui| {
                ui.set_width(260.0);
                card(ui, |ui| {
                    ui.set_width(232.0);
                    ui.set_min_height(height - 30.0);
                    ui.add(
                        egui::TextEdit::singleline(&mut docs.query)
                            .hint_text(format!("{} Search docs…", icon::MAGNIFYING_GLASS))
                            .desired_width(f32::INFINITY),
                    );
                    ui.add_space(6.0);
                    let q = docs.query.trim().to_lowercase();
                    egui::ScrollArea::vertical()
                        .id_salt("doc_list")
                        .auto_shrink([false, true])
                        .show(ui, |ui| {
                            let mut shown = 0;
                            for (i, d) in DOCS.iter().enumerate() {
                                let secs = &docs.sections[i];
                                let n = count_matches(d.text, &q) + count_matches(d.title, &q);
                                if !q.is_empty() && n == 0 {
                                    continue;
                                }
                                shown += 1;
                                let sel = docs.selected == i;
                                ui.horizontal(|ui| {
                                    let r = ui.add(
                                        egui::Button::selectable(
                                            sel,
                                            format!("{}  {}", d.icon, d.title),
                                        )
                                        .min_size(
                                            egui::vec2(
                                                if q.is_empty() { 232.0 } else { 180.0 },
                                                28.0,
                                            ),
                                        ),
                                    );
                                    if r.on_hover_text(d.file).clicked() {
                                        open = Some((i, Some(0)));
                                    }
                                    if !q.is_empty() {
                                        pill(ui, n.to_string(), p.accent)
                                            .on_hover_text(format!("{n} match(es)"));
                                    }
                                });
                                // Outline: the selected doc's headings, or the
                                // sections that match the search.
                                let items: Vec<usize> = if q.is_empty() {
                                    if !sel {
                                        continue;
                                    }
                                    (0..secs.len())
                                        .filter(|&j| (2..=3).contains(&secs[j].level))
                                        .collect()
                                } else {
                                    (0..secs.len())
                                        .filter(|&j| {
                                            secs[j].level > 0
                                                && count_matches(&d.text[secs[j].range.clone()], &q)
                                                    > 0
                                        })
                                        .collect()
                                };
                                for j in items {
                                    let s = &secs[j];
                                    let indent = 14.0 + 10.0 * s.level.saturating_sub(2) as f32;
                                    ui.horizontal(|ui| {
                                        ui.add_space(indent);
                                        let t =
                                            RichText::new(&s.title).size(12.5).color(p.text_weak);
                                        if ui
                                            .add(egui::Button::new(t).frame(false))
                                            .on_hover_text("Jump to section")
                                            .clicked()
                                        {
                                            open = Some((i, Some(j)));
                                        }
                                    });
                                }
                            }
                            if shown == 0 {
                                ui.label(RichText::new("No matches.").color(p.text_weak));
                            }
                        });
                });
            });

            // Right: the document.
            ui.vertical(|ui| {
                card(ui, |ui| {
                    ui.set_min_height(height - 30.0);
                    ui.set_width(ui.available_width());
                    let i = docs.selected;
                    let d = &DOCS[i];
                    ui.horizontal(|ui| {
                        ui.label(RichText::new(d.icon).size(15.0).color(p.accent));
                        ui.label(semibold(d.title).color(p.text_weak));
                        ui.label(RichText::new(format!("docs/{}", d.file)).weak().small());
                    });
                    ui.separator();
                    egui::ScrollArea::vertical()
                        .id_salt(("doc_view", i))
                        .auto_shrink([false, false])
                        .max_height(height - 80.0)
                        .show(ui, |ui| {
                            ui.set_max_width(ui.available_width().min(860.0));
                            for (j, s) in docs.sections[i].iter().enumerate() {
                                let text = &d.text[s.range.clone()];
                                let r = ui
                                    .push_id(j, |ui| {
                                        CommonMarkViewer::new().show(ui, &mut docs.cache, text)
                                    })
                                    .inner;
                                if docs.jump == Some(j) {
                                    ui.scroll_to_rect(r.response.rect, Some(egui::Align::TOP));
                                    docs.jump = None;
                                }
                            }
                            if docs.jump.is_some() {
                                docs.jump = None;
                            }
                        });
                });
            });
        });

        if let Some(file) = docs.take_link_click() {
            docs.open(file, &[]);
        }
        if let Some((i, j)) = open {
            docs.selected = i;
            docs.jump = j;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn splits_sections_outside_code() {
        let md =
            "intro\n# Title\ntext\n## Part A {#a}\n```\n# not a heading\n```\n### Sub ###\nx\n";
        let s = sections(md);
        let t: Vec<_> = s.iter().map(|s| (s.level, s.title.as_str())).collect();
        assert_eq!(t, [(0, ""), (1, "Title"), (2, "Part A"), (3, "Sub")]);
        assert_eq!(s.iter().map(|s| s.range.len()).sum::<usize>(), md.len());
        assert_eq!(find_section(&s, &["nope", "part"]), Some(2));
        assert_eq!(find_section(&s, &["nope"]), None);
        assert!(heading("#hashtag").is_none());
        assert!(heading("    # code").is_none());
    }

    #[test]
    fn all_docs_embedded() {
        for d in &DOCS {
            assert!(!d.text.trim().is_empty(), "{} is empty", d.file);
            assert!(!sections(d.text).is_empty());
        }
    }

    #[test]
    fn open_selects_doc_and_section() {
        let mut ui = DocsUi::default();
        ui.open("safety.md", &[]);
        assert_eq!(DOCS[ui.selected].file, "safety.md");
        assert_eq!(ui.jump, Some(0));
        ui.open("missing.md", &[]);
        assert_eq!(DOCS[ui.selected].file, "safety.md");
    }
}
