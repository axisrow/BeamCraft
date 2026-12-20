// SPDX-License-Identifier: MPL-2.0
// SPDX-FileCopyrightText: 2026 Apibim

//! Linux folder selection. Some desktop portals offer navigation without a way to
//! confirm the current directory. Keep the selection explicit even in empty folders.

use super::{Path, PathBuf, Receiver, Selection, mpsc};
use crate::theme::{self, Kind};

const LIMIT: usize = 4096;
struct Listing {
    dirs: Vec<PathBuf>,
    truncated: bool,
}

fn list(path: &Path) -> std::io::Result<Listing> {
    let mut dirs = Vec::new();
    let mut entries = std::fs::read_dir(path)?;
    for entry in entries.by_ref().take(LIMIT).flatten() {
        if entry.path().is_dir() {
            dirs.push(entry.path());
        }
    }
    dirs.sort();
    Ok(Listing {
        dirs,
        truncated: entries.next().is_some(),
    })
}

pub(super) struct Chooser {
    title: &'static str,
    path: PathBuf,
    typed: String,
    listing: Option<Result<Listing, String>>,
    job: Option<Receiver<Result<Listing, String>>>,
    reply: mpsc::Sender<Selection>,
}

impl Chooser {
    pub(super) fn new(
        ctx: &egui::Context,
        title: &'static str,
        start: Option<&Path>,
        reply: mpsc::Sender<Selection>,
    ) -> Self {
        let path = start
            .filter(|p| !p.as_os_str().is_empty())
            .map(Path::to_owned)
            .or_else(std::env::home_dir)
            .unwrap_or_else(|| PathBuf::from("/"));
        let mut chooser = Self {
            title,
            path: PathBuf::new(),
            typed: String::new(),
            listing: None,
            job: None,
            reply,
        };
        chooser.navigate(ctx, path);
        chooser
    }

    fn navigate(&mut self, ctx: &egui::Context, path: PathBuf) {
        let path = std::path::absolute(&path).unwrap_or(path);
        self.typed = path.to_string_lossy().into_owned();
        self.path = path.clone();
        self.listing = None;
        let (tx, rx) = mpsc::channel();
        let wake = ctx.clone();
        match std::thread::Builder::new()
            .name("beamcraft-folders".into())
            .spawn(move || {
                let _ = tx.send(list(&path).map_err(|e| e.to_string()));
                wake.request_repaint();
            }) {
            Ok(_) => self.job = Some(rx),
            Err(error) => self.listing = Some(Err(error.to_string())),
        }
    }

    pub(super) fn show(&mut self, ctx: &egui::Context) -> bool {
        if let Some(job) = &self.job {
            match job.try_recv() {
                Ok(result) => self.listing = Some(result),
                Err(mpsc::TryRecvError::Disconnected) => {
                    self.listing = Some(Err("Folder listing failed".into()))
                }
                Err(mpsc::TryRecvError::Empty) => {}
            }
            if self.listing.is_some() {
                self.job = None;
            }
        }
        let mut next = None;
        let mut select = false;
        let mut cancel = false;
        let modal = egui::Modal::new(egui::Id::unique("folder-picker")).show(ctx, |ui| {
            ui.set_width((ctx.content_rect().width() - 64.).clamp(260., 620.));
            ui.heading(self.title);
            ui.horizontal(|ui| {
                if ui.button("Home").clicked() {
                    next = std::env::home_dir();
                }
                if ui
                    .add_enabled(self.path.parent().is_some(), egui::Button::new("Up"))
                    .clicked()
                {
                    next = self.path.parent().map(Path::to_owned);
                }
                let edit = ui.add(
                    egui::TextEdit::singleline(&mut self.typed)
                        .char_limit(16384)
                        .desired_width((ui.available_width() - 54.).max(60.)),
                );
                if ui.button("Go").clicked()
                    || (edit.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter)))
                {
                    next = Some(PathBuf::from(&self.typed));
                }
            });
            ui.separator();
            egui::ScrollArea::vertical()
                .id_salt(&self.path)
                .max_height((ctx.content_rect().height() * 0.48).min(350.))
                .auto_shrink([false, false])
                .show(ui, |ui| match &self.listing {
                    None => {
                        ui.spinner();
                    }
                    Some(Err(error)) => {
                        ui.label(error);
                    }
                    Some(Ok(listing)) => {
                        if listing.truncated {
                            ui.label(
                                "Large folder. Enter a path above to reach an unlisted folder.",
                            );
                        }
                        if listing.dirs.is_empty() {
                            ui.weak("No subfolders");
                        }
                        for dir in &listing.dirs {
                            let label = dir.file_name().unwrap_or_default().to_string_lossy();
                            if ui
                                .add(egui::Button::new(label.as_ref()).frame(false).truncate())
                                .clicked()
                            {
                                next = Some(dir.clone());
                            }
                        }
                    }
                });
            ui.separator();
            ui.horizontal(|ui| {
                let ready = matches!(self.listing, Some(Ok(_)))
                    && self.typed == self.path.to_string_lossy();
                select = theme::button(ui, Kind::Primary, "Select folder", ready).clicked();
                cancel = theme::button(ui, Kind::Secondary, "Cancel", true).clicked();
            });
        });
        if cancel || modal.should_close() || select {
            let _ = self.reply.send(Ok(select.then(|| self.path.clone())));
            return true;
        }
        if let Some(path) = next {
            self.navigate(ctx, path);
        }
        false
    }
}

#[cfg(test)]
mod tests {
    use super::super::{FileChoice, Picker};
    use std::time::{Duration, Instant};

    #[test]
    fn navigate_then_confirm_an_empty_folder() {
        let root = std::env::temp_dir().join(format!("beamcraft-folder-{}", std::process::id()));
        let child = root.join("New models");
        std::fs::create_dir_all(&child).unwrap();
        let ctx = egui::Context::default();
        crate::app::inter(&ctx);
        crate::theme::install(&ctx);
        let mut picker = Picker::default();
        picker
            .start(
                &ctx,
                (),
                FileChoice::Folder,
                "Where to create the model",
                Some(&root),
            )
            .unwrap();
        let mut frame = |events| {
            let output = ctx.run_ui(
                egui::RawInput {
                    screen_rect: Some(egui::Rect::from_min_size(
                        egui::Pos2::ZERO,
                        egui::vec2(900., 700.),
                    )),
                    events,
                    ..Default::default()
                },
                |ui| picker.show_folder(ui.ctx()),
            );
            let labels = output
                .shapes
                .iter()
                .filter_map(|s| {
                    if let egui::Shape::Text(t) = &s.shape {
                        Some((t.galley.text().to_owned(), t.pos + t.galley.size() * 0.5))
                    } else {
                        None
                    }
                })
                .collect::<Vec<_>>();
            output.drop_without_applying_deltas();
            labels
        };
        for (ready, button) in [
            ("New models", "New models"),
            ("No subfolders", "Select folder"),
        ] {
            let deadline = Instant::now() + Duration::from_secs(5);
            while !frame(vec![]).iter().any(|(label, _)| label == ready) {
                assert!(Instant::now() < deadline, "missing {ready}");
                std::thread::sleep(Duration::from_millis(10));
            }
            let pos = frame(vec![])
                .into_iter()
                .find(|(label, _)| label == button)
                .unwrap()
                .1;
            let mouse = |pressed| egui::Event::PointerButton {
                pos,
                button: egui::PointerButton::Primary,
                pressed,
                modifiers: Default::default(),
            };
            frame(vec![
                egui::Event::PointerMoved(pos),
                mouse(true),
                mouse(false),
            ]);
        }
        assert_eq!(picker.poll(), Some(((), Ok(Some(child.clone())))));
        std::fs::remove_dir(child).unwrap();
        std::fs::remove_dir(root).unwrap();
    }
}
