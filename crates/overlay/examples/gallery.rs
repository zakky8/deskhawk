//! Draws everything the overlay can show into PNG files, for looking at. It
//! shows no window and sends no input.
//!
//! ```text
//! cargo run --example gallery -- target/presence-gallery
//! cargo run --example gallery -- target/presence-gallery steps
//! ```
//!
//! There is one file for each element, size and theme of the panels, for
//! example `badge-150-light.png`, each with the pictures on a light backdrop
//! and again on a dark one. The same in high contrast at 100%. Then whole
//! scenes: the badge in each state, everything around the controls of a window
//! with the badge at the top and at the bottom. And `step-*`: single steps in
//! a busy window that is drawn here, with what is over it while a step runs,
//! 40 ms, 1 second and 3 seconds after its result. With the word `steps` as a
//! second argument these and the whole scenes are drawn, and no elements.

use std::process::ExitCode;

fn main() -> ExitCode {
    let Some(folder) = std::env::args().nth(1) else {
        eprintln!("usage: gallery FOLDER");
        return ExitCode::from(2);
    };
    match gallery::run(std::path::Path::new(&folder)) {
        Ok(count) => {
            println!("{count} pictures in {folder}");
            ExitCode::SUCCESS
        }
        Err(error) => {
            eprintln!("gallery: {error}");
            ExitCode::FAILURE
        }
    }
}

#[cfg(not(windows))]
mod gallery {
    pub fn run(_folder: &std::path::Path) -> Result<usize, Box<dyn std::error::Error>> {
        Err(Box::new(deskhawk_overlay::Error::Unsupported))
    }
}

#[cfg(windows)]
mod gallery {
    use std::error::Error;
    use std::fs::File;
    use std::io::BufWriter;
    use std::path::Path;

    use deskhawk_overlay::preview::steps::{heading, steps, SCREEN};
    use deskhawk_overlay::preview::{all_elements, all_states, pictures_in, Look, Picture};

    /// A backdrop, from the top of the picture to its bottom.
    #[derive(Clone, Copy)]
    struct Backdrop {
        top: [u8; 3],
        bottom: [u8; 3],
        /// Lines across it, as of text, that show what gets through.
        line: [u8; 3],
    }

    const LIGHT: Backdrop = Backdrop {
        top: [0xFF, 0xFF, 0xFF],
        bottom: [0xEC, 0xEF, 0xF4],
        line: [0xC9, 0xCE, 0xD8],
    };
    const DARK: Backdrop = Backdrop {
        top: [0x1C, 0x1C, 0x20],
        bottom: [0x0C, 0x0C, 0x0E],
        line: [0x34, 0x35, 0x3C],
    };

    /// An opaque picture in the making.
    struct Sheet {
        w: i32,
        h: i32,
        rgb: Vec<u8>,
    }

    impl Sheet {
        fn new(w: i32, h: i32, backdrop: Backdrop) -> Sheet {
            let mut rgb = Vec::with_capacity((w * h * 3) as usize);
            for y in 0..h {
                for x in 0..w {
                    let lined = y % 22 < 2 && x % 190 < 150;
                    for c in 0..3 {
                        let (a, b) = (backdrop.top[c] as i32, backdrop.bottom[c] as i32);
                        let ground = (a + (b - a) * y / h.max(1)) as u8;
                        rgb.push(if lined { backdrop.line[c] } else { ground });
                    }
                }
            }
            Sheet { w, h, rgb }
        }

        fn put(&mut self, picture: &Picture, x0: i32, y0: i32) {
            for y in 0..picture.h {
                for x in 0..picture.w {
                    let (to_x, to_y) = (x0 + x, y0 + y);
                    if to_x < 0 || to_y < 0 || to_x >= self.w || to_y >= self.h {
                        continue;
                    }
                    let pixel = picture.px[(y * picture.w + x) as usize];
                    let rest = 255 - (pixel >> 24);
                    let at = ((to_y * self.w + to_x) * 3) as usize;
                    for (c, shift) in [16, 8, 0].into_iter().enumerate() {
                        let under = (self.rgb[at + c] as u32 * rest + 127) / 255;
                        self.rgb[at + c] = ((pixel >> shift & 0xFF) + under).min(255) as u8;
                    }
                }
            }
        }

        fn save(&self, path: &Path) -> Result<(), Box<dyn Error>> {
            let file = BufWriter::new(File::create(path)?);
            let mut encoder = png::Encoder::new(file, self.w as u32, self.h as u32);
            encoder.set_color(png::ColorType::Rgb);
            encoder.set_depth(png::BitDepth::Eight);
            encoder.write_header()?.write_image_data(&self.rgb)?;
            Ok(())
        }
    }

    impl Sheet {
        /// Put another sheet under this one.
        fn over(mut self, under: &Sheet) -> Sheet {
            self.rgb.extend_from_slice(&under.rgb);
            self.h += under.h;
            self
        }
    }

    fn layout_dp(length: f64, dpi: u32) -> i32 {
        (length * f64::from(dpi) / 96.0).round() as i32
    }

    /// Set the pictures out in rows, on each backdrop.
    fn both(all: &[Picture], dpi: u32) -> Sheet {
        sheet(all, dpi, LIGHT).over(&sheet(all, dpi, DARK))
    }

    /// Set the pictures out in rows.
    fn sheet(all: &[Picture], dpi: u32, backdrop: Backdrop) -> Sheet {
        let gap = (12 * dpi / 96) as i32;
        let widest = all.iter().map(|p| p.w).max().unwrap_or(1);
        let row = widest.max((520 * dpi / 96) as i32);
        let (mut x, mut y, mut tall, mut wide) = (gap, gap, 0, 0);
        let mut places = Vec::new();
        for picture in all {
            if x > gap && x + picture.w > row + gap {
                (x, y, tall) = (gap, y + tall + gap, 0);
            }
            places.push((x, y));
            x += picture.w + gap;
            tall = tall.max(picture.h);
            wide = wide.max(x);
        }
        let mut sheet = Sheet::new(wide, y + tall + gap, backdrop);
        for (picture, (x, y)) in all.iter().zip(places) {
            sheet.put(picture, x, y);
        }
        sheet
    }

    pub fn run(folder: &Path) -> Result<usize, Box<dyn Error>> {
        std::fs::create_dir_all(folder)?;
        let mut count = 0;
        let mut save = |sheet: Sheet, name: String| {
            count += 1;
            sheet.save(&folder.join(name))
        };
        let only_steps = std::env::args().nth(2).is_some();
        let sizes = [(96, 100), (144, 150), (192, 200)];
        for (dpi, percent) in sizes.into_iter().filter(|_| !only_steps) {
            for (look, theme) in [(Look::Dark, "dark"), (Look::Light, "light")] {
                for (element, all) in pictures_in(dpi, look) {
                    save(both(&all, dpi), format!("{element}-{percent}-{theme}.png"))?;
                }
            }
        }
        for (element, all) in pictures_in(96, Look::Contrast) {
            save(both(&all, 96), format!("{element}-100-contrast.png"))?;
        }
        let grey = |v: u8| Backdrop {
            top: [v, v.saturating_add(4), v.saturating_add(10)],
            bottom: [v, v.saturating_add(4), v.saturating_add(10)],
            line: [v, v.saturating_add(4), v.saturating_add(10)],
        };
        for (dpi, percent) in [(96, 100), (144, 150), (192, 200)] {
            let d = |v: i32| v * dpi as i32 / 96;
            let looks = [
                (Look::Dark, "dark", grey(0x1B), grey(0x5C)),
                (Look::Light, "light", grey(0xF4), grey(0xE8)),
                (Look::Contrast, "contrast", grey(0x00), grey(0x00)),
            ];
            for (look, theme, window, desk) in looks {
                let mut scenes = vec![(all_states(dpi, look), 450, 702, desk, "states")];
                for (low, name) in [(false, "scene"), (true, "scene-low")] {
                    scenes.push((all_elements(dpi, look, low), 900, 540, window, name));
                }
                for (all, w, h, backdrop, name) in scenes {
                    let mut sheet = Sheet::new(d(w), d(h), backdrop);
                    for picture in all {
                        sheet.put(&picture, picture.x, picture.y);
                    }
                    save(sheet, format!("{name}-{percent}-{theme}.png"))?;
                }
            }
        }
        for (dpi, percent) in [(96, 100), (144, 150)] {
            let looks = [
                (Look::Dark, "dark", grey(0x10)),
                (Look::Light, "light", grey(0xDC)),
            ];
            for (look, theme, ground) in looks {
                for (name, moments) in steps(dpi, look)? {
                    let d = |v: f64| layout_dp(v, dpi);
                    let (gap, head) = (d(12.0), d(26.0));
                    let (w, h) = (d(SCREEN.0), d(SCREEN.1));
                    let mut sheet = Sheet::new(3 * gap + 2 * w, 3 * gap + 2 * (h + head), ground);
                    for (i, (label, pictures)) in (0..).zip(moments) {
                        let x = gap + (i % 2) * (w + gap);
                        let y = gap + (i / 2) * (h + head + gap);
                        if let Some(line) = heading(&label, dpi, look) {
                            sheet.put(&line, x, y);
                        }
                        for picture in pictures {
                            sheet.put(&picture, x + picture.x, y + head + picture.y);
                        }
                    }
                    save(sheet, format!("step-{name}-{percent}-{theme}.png"))?;
                }
            }
        }
        Ok(count)
    }
}
