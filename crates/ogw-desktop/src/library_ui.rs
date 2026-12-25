use std::collections::HashMap;
use std::path::PathBuf;

use egui::{Color32, RichText, TextureId, Vec2};
use ogw_engine::{GameLibrary, GameLibraryEntry};
use ogw_gfx::decode_png_rgba;

/// Decoded cover-art texture cache (`ICON0.PNG` and `PIC1.PNG`) registered with `egui-wgpu`.
#[derive(Default)]
pub struct LibraryCoverTextures {
    entries: HashMap<PathBuf, (TextureId, wgpu::Texture, [u32; 2])>,
    failed: HashMap<PathBuf, ()>,
}

impl LibraryCoverTextures {
    pub fn get_or_load<F>(&mut self, path: &PathBuf, mut upload: F) -> Option<(TextureId, [u32; 2])>
    where
        F: FnMut(u32, u32, &[u8]) -> (wgpu::Texture, TextureId),
    {
        if let Some((id, _, dims)) = self.entries.get(path) {
            return Some((*id, *dims));
        }
        if self.failed.contains_key(path) {
            return None;
        }
        let Ok(bytes) = std::fs::read(path) else {
            self.failed.insert(path.clone(), ());
            return None;
        };
        let Ok(img) = decode_png_rgba(&bytes) else {
            self.failed.insert(path.clone(), ());
            return None;
        };
        let (tex, id) = upload(img.width, img.height, &img.rgba);
        let dims = [img.width, img.height];
        self.entries.insert(path.clone(), (id, tex, dims));
        Some((id, dims))
    }

    pub fn invalidate_path(&mut self, path: &PathBuf) {
        self.failed.remove(path);
        self.entries.remove(path);
    }
}

/// User actions emitted by the native Game Library Launcher UI.
#[derive(Debug, Clone)]
pub enum LibraryAction {
    LaunchPlay(String),
    LaunchExplorer(String),
    AddIso,
    AddUmdFolder,
    ScanFolder,
    AttachDisc2Iso(String),
    AttachDisc2Folder(String),
    AddOverrideDir(String),
    RemoveOverrideDir(String, usize),
    PickCustomFont(String),
    ClearCustomFont(String),
    RemoveGame(String),
}

/// Renders the native Game Library Launcher (`egui` + `wgpu` cover art textures) and returns
/// any triggered [`LibraryAction`].
#[allow(clippy::too_many_arguments)]
pub fn render_library_ui<F>(
    ctx: &egui::Context,
    library: &GameLibrary,
    selected_series_id: &mut Option<String>,
    search_filter: &mut String,
    status_message: &str,
    covers: &mut LibraryCoverTextures,
    mut upload_rgba: F,
) -> Option<LibraryAction>
where
    F: FnMut(u32, u32, &[u8]) -> (wgpu::Texture, TextureId),
{
    let mut action: Option<LibraryAction> = None;

    // Ensure selection points to a valid game if library is non-empty
    if selected_series_id
        .as_deref()
        .is_none_or(|id| library.find_game(id).is_none())
    {
        *selected_series_id = library.games.first().map(|g| g.logical_series_id.clone());
    }

    // Top launcher toolbar
    egui::TopBottomPanel::top("library_top_bar").show(ctx, |ui| {
        ui.add_space(4.0);
        ui.horizontal_wrapped(|ui| {
            ui.label(
                RichText::new("OpenGuyzware — Game Library")
                    .strong()
                    .size(16.0)
                    .color(Color32::from_rgb(160, 220, 255)),
            );
            ui.separator();
            if ui
                .button("+ Add ISO")
                .on_hover_text("Add a PSP UMD .iso image to your library")
                .clicked()
            {
                action = Some(LibraryAction::AddIso);
            }
            if ui
                .button("+ Add UMD Folder")
                .on_hover_text("Add an extracted PSP UMD directory to your library")
                .clicked()
            {
                action = Some(LibraryAction::AddUmdFolder);
            }
            if ui
                .button("Scan Folder...")
                .on_hover_text("Scan a folder for .iso / UMD dumps and auto-pair multi-disc titles")
                .clicked()
            {
                action = Some(LibraryAction::ScanFolder);
            }
            ui.separator();
            ui.label("Filter:");
            ui.add(
                egui::TextEdit::singleline(search_filter)
                    .desired_width(170.0)
                    .hint_text("Title or Disc ID..."),
            );
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                ui.label(
                    RichText::new(format!("{} title(s)", library.games.len()))
                        .weak()
                        .size(12.0),
                );
            });
        });
        ui.add_space(3.0);
    });

    // Bottom status bar
    egui::TopBottomPanel::bottom("library_status_bar").show(ctx, |ui| {
        ui.horizontal(|ui| {
            ui.label(RichText::new(status_message).weak());
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                ui.label(
                    RichText::new("Double-click any game card to launch • Multi-disc titles auto-pair via logical_series_id")
                        .weak()
                        .size(11.0),
                );
            });
        });
    });

    // Right inspector & per-game configuration panel
    if let Some(sel_id) = selected_series_id.clone() {
        if let Some(game) = library.find_game(&sel_id) {
            egui::SidePanel::right("library_inspector")
                .default_width(340.0)
                .min_width(290.0)
                .show(ctx, |ui| {
                    egui::ScrollArea::vertical().show(ui, |ui| {
                        render_selected_game_inspector(
                            ui,
                            game,
                            covers,
                            &mut upload_rgba,
                            &mut action,
                        );
                    });
                });
        }
    }

    // Center responsive game card grid
    egui::CentralPanel::default().show(ctx, |ui| {
        if library.games.is_empty() {
            ui.centered_and_justified(|ui| {
                ui.vertical_centered(|ui| {
                    ui.add_space(40.0);
                    ui.label(
                        RichText::new("Your OpenGuyzware Library is Empty")
                            .strong()
                            .size(20.0)
                            .color(Color32::from_rgb(175, 225, 255)),
                    );
                    ui.add_space(10.0);
                    ui.label(
                        "Add legally dumped PSP Guyzware .iso files or extracted UMD directories.",
                    );
                    ui.label(
                        RichText::new(
                            "Real ICON0.PNG / PIC1.PNG cover art and PARAM.SFO titles load directly from disc, and multi-disc games (e.g. Oreimo Tsuzuku) pair automatically.",
                        )
                        .weak(),
                    );
                    ui.add_space(16.0);
                    ui.horizontal(|ui| {
                        if ui.button("  + Add .iso Image  ").clicked() {
                            action = Some(LibraryAction::AddIso);
                        }
                        if ui.button("  + Add UMD Folder  ").clicked() {
                            action = Some(LibraryAction::AddUmdFolder);
                        }
                        if ui.button("  Scan ROM Folder...  ").clicked() {
                            action = Some(LibraryAction::ScanFolder);
                        }
                    });
                });
            });
            return;
        }

        let q = search_filter.trim().to_ascii_lowercase();
        let visible_games: Vec<&GameLibraryEntry> = library
            .games
            .iter()
            .filter(|g| {
                if q.is_empty() {
                    return true;
                }
                g.title.to_ascii_lowercase().contains(&q)
                    || g.logical_series_id.to_ascii_lowercase().contains(&q)
                    || g.discs
                        .iter()
                        .any(|d| d.disc_id.to_ascii_lowercase().contains(&q))
            })
            .collect();

        egui::ScrollArea::vertical().show(ui, |ui| {
            let avail_w = ui.available_width().max(260.0);
            let card_w = 236.0f32;
            let gap = 12.0f32;
            let cols = ((avail_w + gap) / (card_w + gap)).floor().max(1.0) as usize;

            for chunk in visible_games.chunks(cols) {
                ui.horizontal(|ui| {
                    for game in chunk {
                        let is_selected =
                            selected_series_id.as_deref() == Some(game.logical_series_id.as_str());
                        let icon_tex = game
                            .icon0_cache_path
                            .as_ref()
                            .and_then(|p| covers.get_or_load(p, &mut upload_rgba));

                        let border_col = if is_selected {
                            Color32::from_rgb(120, 215, 255)
                        } else {
                            Color32::from_rgb(65, 80, 110)
                        };
                        let bg_col = if is_selected {
                            Color32::from_rgb(26, 44, 72)
                        } else {
                            Color32::from_rgb(18, 24, 38)
                        };

                        let resp = egui::Frame::NONE
                            .fill(bg_col)
                            .stroke(egui::Stroke::new(
                                if is_selected { 2.0_f32 } else { 1.0_f32 },
                                border_col,
                            ))
                            .corner_radius(6.0)
                            .inner_margin(8.0)
                            .show(ui, |ui| {
                                ui.set_width(card_w - 16.0);
                                ui.set_min_height(150.0);

                                // ICON0.PNG cover art (natural aspect ratio for PSP 144×80 and PS3 320×176)
                                let img_w = card_w - 16.0;
                                let img_h = 92.0;
                                if let Some((tex_id, dims)) = icon_tex {
                                    let fit = fit_aspect_size(dims, img_w, img_h);
                                    ui.add_sized(
                                        Vec2::new(img_w, img_h),
                                        egui::Image::new((tex_id, fit)).corner_radius(4.0),
                                    );
                                } else {
                                    let (rect, _) = ui.allocate_exact_size(
                                        Vec2::new(img_w, img_h),
                                        egui::Sense::hover(),
                                    );
                                    ui.painter().rect_filled(
                                        rect,
                                        4.0,
                                        Color32::from_rgb(12, 16, 28),
                                    );
                                    ui.painter().text(
                                        rect.center(),
                                        egui::Align2::CENTER_CENTER,
                                        &game.logical_series_id,
                                        egui::FontId::proportional(14.0),
                                        Color32::from_rgb(130, 165, 215),
                                    );
                                }

                                ui.add_space(5.0);
                                let title_trunc: String = game.title.chars().take(28).collect();
                                ui.label(RichText::new(title_trunc).strong().size(13.0));

                                ui.horizontal_wrapped(|ui| {
                                    ui.label(
                                        RichText::new(&game.logical_series_id)
                                            .size(11.0)
                                            .color(Color32::from_rgb(145, 195, 245)),
                                    );
                                    if game.is_multi_disc() {
                                        ui.colored_label(
                                            Color32::from_rgb(110, 235, 190),
                                            format!("• {} Discs", game.discs.len()),
                                        );
                                    } else if game.disc_total > 1 {
                                        ui.colored_label(
                                            Color32::from_rgb(245, 195, 105),
                                            format!("• 1/{} Discs", game.disc_total),
                                        );
                                    }
                                    if !game.override_dirs.is_empty() {
                                        ui.colored_label(
                                            Color32::from_rgb(180, 230, 130),
                                            format!("• {} Mod(s)", game.override_dirs.len()),
                                        );
                                    }
                                    if game.custom_font_path.is_some() {
                                        ui.colored_label(
                                            Color32::from_rgb(215, 175, 255),
                                            "• Font",
                                        );
                                    }
                                });
                            })
                            .response
                            .interact(egui::Sense::click());

                        if resp.clicked() {
                            *selected_series_id = Some(game.logical_series_id.clone());
                        }
                        if resp.double_clicked() {
                            *selected_series_id = Some(game.logical_series_id.clone());
                            action = Some(LibraryAction::LaunchPlay(
                                game.logical_series_id.clone(),
                            ));
                        }
                    }
                });
                ui.add_space(gap);
            }
        });
    });

    action
}

fn render_selected_game_inspector<F>(
    ui: &mut egui::Ui,
    game: &GameLibraryEntry,
    covers: &mut LibraryCoverTextures,
    upload_rgba: &mut F,
    action: &mut Option<LibraryAction>,
) where
    F: FnMut(u32, u32, &[u8]) -> (wgpu::Texture, TextureId),
{
    let sid = game.logical_series_id.clone();

    // Hero PIC1.PNG backdrop (PSP 480×272 or PS3 1920×1080) or ICON0.PNG fallback
    let hero_path = game
        .pic1_cache_path
        .as_ref()
        .or(game.icon0_cache_path.as_ref());
    if let Some(p) = hero_path {
        if let Some((tex_id, dims)) = covers.get_or_load(p, upload_rgba) {
            let max_w = ui.available_width().max(240.0);
            let fit = fit_aspect_size(dims, max_w, max_w * 0.75);
            ui.add(egui::Image::new((tex_id, fit)).corner_radius(5.0));
            ui.add_space(6.0);
        }
    }

    ui.label(RichText::new(&game.title).strong().size(16.0));
    ui.label(
        RichText::new(format!(
            "{} • {:?} • {:?}",
            game.logical_series_id, game.generation, game.portrait_backend
        ))
        .weak()
        .size(12.0),
    );
    if let Some(ts) = game.last_played_unix {
        ui.label(
            RichText::new(format!("Last played (unix): {ts}"))
                .weak()
                .size(11.0),
        );
    }

    ui.add_space(8.0);
    let can_launch = game.has_available_disc();
    ui.horizontal(|ui| {
        if ui
            .add_enabled(
                can_launch,
                egui::Button::new(RichText::new("▶ Play Visual Novel").strong().size(14.0)),
            )
            .clicked()
        {
            *action = Some(LibraryAction::LaunchPlay(sid.clone()));
        }
        if ui
            .add_enabled(can_launch, egui::Button::new("Asset Explorer"))
            .clicked()
        {
            *action = Some(LibraryAction::LaunchExplorer(sid.clone()));
        }
    });
    if !can_launch {
        ui.colored_label(
            Color32::from_rgb(255, 120, 120),
            "Disc path not found on disk — re-add ISO or folder.",
        );
    }

    ui.separator();
    ui.label(RichText::new("Paired Discs").strong());
    for disc in &game.discs {
        let exists = disc.path.exists();
        ui.horizontal_wrapped(|ui| {
            let status_col = if exists {
                Color32::from_rgb(130, 225, 165)
            } else {
                Color32::from_rgb(255, 120, 120)
            };
            ui.colored_label(
                status_col,
                format!("Disc {} [{}]", disc.disc_number, disc.disc_id),
            );
            let fname = disc
                .path
                .file_name()
                .map(|s| s.to_string_lossy().into_owned())
                .unwrap_or_else(|| disc.path.display().to_string());
            ui.label(RichText::new(fname).weak().size(11.0));
        });
    }
    ui.horizontal(|ui| {
        if ui.button("+ Attach Disc 2 (.iso)").clicked() {
            *action = Some(LibraryAction::AttachDisc2Iso(sid.clone()));
        }
        if ui.button("+ Disc 2 Folder").clicked() {
            *action = Some(LibraryAction::AttachDisc2Folder(sid.clone()));
        }
    });

    ui.separator();
    ui.label(RichText::new("Mod / Fan-Translation Overrides").strong());
    if game.override_dirs.is_empty() {
        ui.label(RichText::new("None configured").weak().size(11.5));
    } else {
        for (i, dir) in game.override_dirs.iter().enumerate() {
            ui.horizontal(|ui| {
                if ui
                    .small_button("×")
                    .on_hover_text("Remove override")
                    .clicked()
                {
                    *action = Some(LibraryAction::RemoveOverrideDir(sid.clone(), i));
                }
                ui.label(RichText::new(dir.display().to_string()).size(11.5));
            });
        }
    }
    if ui.button("+ Add Mod / Translation Folder").clicked() {
        *action = Some(LibraryAction::AddOverrideDir(sid.clone()));
    }

    ui.separator();
    ui.label(RichText::new("Custom Font (.ttf / .otf)").strong());
    if let Some(ref fpath) = game.custom_font_path {
        let fname = fpath
            .file_name()
            .map(|s| s.to_string_lossy().into_owned())
            .unwrap_or_else(|| fpath.display().to_string());
        ui.label(RichText::new(fname).color(Color32::from_rgb(215, 185, 255)));
    } else {
        ui.label(
            RichText::new("System default CJK/Latin font")
                .weak()
                .size(11.5),
        );
    }
    ui.horizontal(|ui| {
        if ui.button("Choose Font...").clicked() {
            *action = Some(LibraryAction::PickCustomFont(sid.clone()));
        }
        if game.custom_font_path.is_some() && ui.button("Reset Font").clicked() {
            *action = Some(LibraryAction::ClearCustomFont(sid.clone()));
        }
    });

    ui.separator();
    if ui
        .button(RichText::new("Remove from Library").color(Color32::from_rgb(255, 145, 145)))
        .clicked()
    {
        *action = Some(LibraryAction::RemoveGame(sid));
    }
}

/// Computes a display size that fits `dims` within `max_w × max_h` without distorting aspect ratio
/// (defaulting to 16:9 if dimensions are zero).
fn fit_aspect_size(dims: [u32; 2], max_w: f32, max_h: f32) -> Vec2 {
    let (nat_w, nat_h) = if dims[0] > 0 && dims[1] > 0 {
        (dims[0] as f32, dims[1] as f32)
    } else {
        (16.0, 9.0)
    };
    let scale = (max_w / nat_w).min(max_h / nat_h).max(0.0);
    Vec2::new(nat_w * scale, nat_h * scale)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fits_psp_and_ps3_cover_aspect_ratios_without_distortion() {
        let ps3 = fit_aspect_size([1920, 1080], 320.0, 240.0);
        assert!((ps3.x - 320.0).abs() < 1e-3);
        assert!((ps3.y - 180.0).abs() < 1e-3);

        let psp = fit_aspect_size([480, 272], 320.0, 240.0);
        assert!((psp.x - 320.0).abs() < 1e-3);
        assert!((psp.y - (320.0 * 272.0 / 480.0)).abs() < 1e-3);

        let icon = fit_aspect_size([320, 176], 220.0, 92.0);
        assert!((icon.y - 92.0).abs() < 1e-3);
        assert!((icon.x / icon.y - 320.0 / 176.0).abs() < 1e-3);
    }
}
