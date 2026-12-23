mod admin;
mod analyzer;
mod app;
mod apps;
mod docker;
mod duplicates;
mod history;
mod platform;
mod scan;
mod xcode;

use eframe::egui;

const APP_NAME: &str = "Strictly Mac Cleaner";

/// Draws the 64×64 window icon: a blue rounded tile with a check mark and a sparkle.
fn app_icon() -> egui::IconData {
    const SIZE: usize = 64;
    let mut rgba = vec![0_u8; SIZE * SIZE * 4];
    let put = |rgba: &mut [u8], x: usize, y: usize, color: [u8; 4]| {
        let i = (y * SIZE + x) * 4;
        rgba[i..i + 4].copy_from_slice(&color);
    };
    for y in 0..SIZE {
        for x in 0..SIZE {
            let dx = x as f32 - x.clamp(11, 53) as f32;
            let dy = y as f32 - y.clamp(11, 53) as f32;
            if dx * dx + dy * dy <= 11.0 * 11.0 {
                let t = (x + y) as f32 / 126.0;
                put(&mut rgba, x, y, [(62.0 + 24.0 * t) as u8, (99.0 + 23.0 * t) as u8, 220, 255]);
            }
        }
    }
    let line = |rgba: &mut [u8], (x0, y0): (f32, f32), (x1, y1): (f32, f32), thickness: f32, color: [u8; 4]| {
        let (vx, vy) = (x1 - x0, y1 - y0);
        let len2 = vx * vx + vy * vy;
        for y in 0..SIZE {
            for x in 0..SIZE {
                let t = (((x as f32 - x0) * vx + (y as f32 - y0) * vy) / len2).clamp(0.0, 1.0);
                let (dx, dy) = (x0 + t * vx - x as f32, y0 + t * vy - y as f32);
                if dx * dx + dy * dy <= thickness * thickness {
                    put(rgba, x, y, color);
                }
            }
        }
    };
    let mint = [201, 255, 232, 255];
    line(&mut rgba, (17.0, 33.0), (27.0, 43.0), 3.8, mint);
    line(&mut rgba, (27.0, 43.0), (47.0, 21.0), 3.8, mint);
    for y in 0..SIZE {
        for x in 0..SIZE {
            if (x as f32 - 47.0).abs() + (y as f32 - 15.0).abs() <= 5.0 {
                put(&mut rgba, x, y, [255, 255, 255, 255]);
            }
        }
    }
    egui::IconData { rgba, width: SIZE as u32, height: SIZE as u32 }
}

fn main() -> eframe::Result {
    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_title(APP_NAME)
            .with_inner_size([1080.0, 720.0])
            .with_min_inner_size([820.0, 560.0])
            .with_icon(app_icon())
            // macOS: the sidebar and content run up under a transparent title bar, like
            // Finder and System Settings. Ignored on other systems.
            .with_fullsize_content_view(true)
            .with_titlebar_shown(false)
            .with_title_shown(false),
        ..Default::default()
    };
    eframe::run_native(
        APP_NAME,
        options,
        Box::new(|cc| {
            app::setup_style(&cc.egui_ctx);
            Ok(Box::new(app::CleanerApp::new(cc.egui_ctx.clone())))
        }),
    )
}
