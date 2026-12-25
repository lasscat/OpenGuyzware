use std::path::PathBuf;

use ogw_engine::GameLibrary;
use ogw_gfx::decode_png_rgba;

pub(crate) fn cmd_scan_library(
    dir: PathBuf,
    out_dir: Option<PathBuf>,
) -> Result<(), Box<dyn std::error::Error>> {
    let cleanup_tmp = out_dir.is_none();
    let root = match out_dir {
        Some(p) => p,
        None => std::env::temp_dir().join(format!(
            "ogw_cli_scan_lib_{}_{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|d| d.as_nanos())
                .unwrap_or(0)
        )),
    };

    let result: Result<(), Box<dyn std::error::Error>> = (|| {
        let lib_json_path = root.join("library.json");
        let cover_dir = root.join("covers");
        let mut lib = GameLibrary::load_or_default(&lib_json_path);
        let report = if dir.is_dir() && !ogw_vfs::is_extracted_umd_dir(&dir) {
            lib.scan_directory(&dir, Some(&cover_dir))
        } else {
            let mut r = ogw_engine::LibraryScanReport {
                scanned_candidates: 1,
                ..Default::default()
            };
            match lib.add_disc(&dir, Some(&cover_dir)) {
                Ok((_, extracted)) => {
                    r.added_or_updated_discs = 1;
                    if extracted {
                        r.covers_extracted = 1;
                    }
                    r.paired_games_count = lib.games.len();
                }
                Err(e) => r.errors.push(format!("{}: {e}", dir.display())),
            }
            r
        };

        lib.save(&lib_json_path)?;
        let reloaded = GameLibrary::load(&lib_json_path)?;

        println!("=== OpenGuyzware GameLibrary Scan ===");
        println!("Source           : {}", dir.display());
        println!("Candidates found : {}", report.scanned_candidates);
        println!("Discs imported   : {}", report.added_or_updated_discs);
        println!("Logical titles   : {}", reloaded.games.len());

        let mut decoded_icons = 0usize;
        let mut decoded_pics = 0usize;

        for entry in &reloaded.games {
            let icon_desc = match &entry.icon0_cache_path {
                Some(p) => {
                    let bytes = std::fs::read(p)?;
                    let img = decode_png_rgba(&bytes)?;
                    decoded_icons += 1;
                    format!("{}x{}", img.width, img.height)
                }
                None => "none".to_string(),
            };
            let pic_desc = match &entry.pic1_cache_path {
                Some(p) => {
                    let bytes = std::fs::read(p)?;
                    let img = decode_png_rgba(&bytes)?;
                    decoded_pics += 1;
                    format!("{}x{}", img.width, img.height)
                }
                None => "none".to_string(),
            };
            let disc_ids: Vec<String> = entry
                .discs
                .iter()
                .map(|d| format!("D{}:{}", d.disc_number, d.disc_id))
                .collect();
            println!(
                "  [{}] \"{}\" | Gen: {:?} | Discs ({}/{}): [{}] | ICON0: {} | PIC1: {}",
                entry.logical_series_id,
                entry.title,
                entry.generation,
                entry.discs.len(),
                entry.disc_total,
                disc_ids.join(", "),
                icon_desc,
                pic_desc
            );
        }

        if !report.errors.is_empty() {
            for e in &report.errors {
                eprintln!("  ERROR: {e}");
            }
            return Err(format!("library scan reported {} error(s)", report.errors.len()).into());
        }
        if reloaded.games.is_empty() {
            return Err("no PSP UMD games found during scan".into());
        }
        println!(
            "Summary          : {} logical cards, {} ICON0 covers decoded, {} PIC1 banners decoded, library.json round-trip OK",
            reloaded.games.len(),
            decoded_icons,
            decoded_pics
        );
        Ok(())
    })();

    if cleanup_tmp {
        let _ = std::fs::remove_dir_all(&root);
    }
    result
}
