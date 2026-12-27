//! Faces and game icons. Only what was asked for in the last frame is loaded.
//! Kept in memory only.

use std::cell::RefCell;
use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use eframe::egui::{self, Color32, ColorImage, TextureHandle, TextureOptions};
use ram_core::roblox::Picture;
use ram_core::{PlaceId, UserId};
use tokio::sync::Semaphore;

use crate::app::App;
use crate::background::update;
use crate::widgets::Face;

/// Pictures kept. About 46 MB of textures when all are faces.
const KEPT: usize = 256;
/// Pictures asked for in one lookup.
const BATCH: usize = 50;
const DOWNLOADS: usize = 4;
/// Seconds before a picture that did not arrive is asked for again.
const RETRY: f64 = 60.0;
/// Roblox is asked for 150 by 150 at most.
const LARGEST_SIDE: u32 = 512;
/// What the PNG decoder may allocate.
const LARGEST_DECODE: usize = 4 * 1024 * 1024;

#[derive(Clone, Copy)]
enum State {
    Loading,
    Ready,
    Missing { until: f64 },
}

struct Entry {
    state: State,
    /// The pass it was last on screen.
    used: u64,
}

pub(crate) struct Pictures {
    wanted: RefCell<HashSet<Picture>>,
    entries: HashMap<Picture, Entry>,
    icons: HashMap<PlaceId, TextureHandle>,
    /// A lookup is on its way.
    looking: bool,
    downloads: Arc<Semaphore>,
}

impl Default for Pictures {
    fn default() -> Self {
        Self {
            wanted: RefCell::default(),
            entries: HashMap::new(),
            icons: HashMap::new(),
            looking: false,
            downloads: Arc::new(Semaphore::new(DOWNLOADS)),
        }
    }
}

impl App {
    /// The face of a user, and a request to load it.
    pub(crate) fn face(&self, user: UserId) -> Option<&Face> {
        self.access
            .pictures
            .wanted
            .borrow_mut()
            .insert(Picture::User(user));
        self.faces.get(&user)
    }

    /// A picture, loaded while it keeps being asked for.
    #[allow(dead_code, reason = "for the screens that show game icons")]
    pub(crate) fn picture(&mut self, of: Picture) -> Option<TextureHandle> {
        self.access.pictures.wanted.get_mut().insert(of);
        match of {
            Picture::User(user) => self.faces.get(&user).map(|face| face.colour.clone()),
            Picture::Place(place) => self.access.pictures.icons.get(&place).cloned(),
        }
    }

    /// Starts loading what the frame just drawn asked for.
    pub(crate) fn load_pictures(&mut self, ctx: &egui::Context) {
        let wanted = std::mem::take(self.access.pictures.wanted.get_mut());
        if !self.settings.general.show_images {
            self.faces.clear();
            self.access.pictures.icons.clear();
            self.access.pictures.entries.clear();
            return;
        }
        let pass = ctx.cumulative_pass_nr();
        let now = ctx.input(|i| i.time);
        for of in &wanted {
            if let Some(entry) = self.access.pictures.entries.get_mut(of) {
                entry.used = pass;
            }
        }
        self.drop_old_pictures(pass);
        if self.access.pictures.looking {
            return;
        }
        let batch: Vec<Picture> = wanted
            .into_iter()
            .filter(|of| !matches!(of, Picture::User(UserId(0)) | Picture::Place(PlaceId(0))))
            .filter(|of| match self.access.pictures.entries.get(of) {
                None => true,
                Some(entry) => matches!(entry.state, State::Missing { until } if now >= until),
            })
            .take(BATCH)
            .collect();
        if batch.is_empty() {
            return;
        }
        for &of in &batch {
            let entry = Entry {
                state: State::Loading,
                used: pass,
            };
            self.access.pictures.entries.insert(of, entry);
        }
        self.access.pictures.looking = true;
        let engine = Arc::clone(&self.engine);
        let poster = self.background.poster.clone();
        self.background.runtime.spawn(async move {
            // A failed lookup is the same as one that knows none of them.
            let found = engine.api().picture_urls(&batch).await.unwrap_or_default();
            poster.post(update(move |app| {
                app.access.pictures.looking = false;
                for of in batch {
                    match found.iter().find(|(have, _)| *have == of) {
                        Some((_, url)) => app.download_picture(of, url.clone()),
                        None => app.place_picture(of, None),
                    }
                }
            }));
        });
    }

    fn download_picture(&self, of: Picture, url: String) {
        let engine = Arc::clone(&self.engine);
        let poster = self.background.poster.clone();
        let downloads = Arc::clone(&self.access.pictures.downloads);
        self.background.runtime.spawn(async move {
            // Never closed.
            let Ok(_permit) = downloads.acquire().await else {
                return;
            };
            let image = match engine.api().picture(&url).await {
                Ok(bytes) => tokio::task::spawn_blocking(move || decode(&bytes))
                    .await
                    .unwrap_or_default(),
                Err(_) => None,
            };
            poster.post(update(move |app| app.place_picture(of, image)));
        });
    }

    /// `None` is a picture that did not arrive.
    fn place_picture(&mut self, of: Picture, image: Option<ColorImage>) {
        // Pictures may have been switched off meanwhile.
        let (Some(window), Some(entry)) = (
            self.background.window(),
            self.access.pictures.entries.get_mut(&of),
        ) else {
            return;
        };
        let Some(image) = image else {
            let until = window.input(|i| i.time) + RETRY;
            entry.state = State::Missing { until };
            return;
        };
        entry.state = State::Ready;
        let smooth = TextureOptions {
            mipmap_mode: Some(egui::TextureFilter::Linear),
            ..TextureOptions::LINEAR
        };
        match of {
            Picture::User(user) => {
                let grey = window.load_texture("face, offline", grey(&image), smooth);
                let colour = window.load_texture("face", image, smooth);
                self.faces.insert(user, Face { colour, grey });
            }
            Picture::Place(place) => {
                let icon = window.load_texture("game icon", image, smooth);
                self.access.pictures.icons.insert(place, icon);
            }
        }
    }

    /// Drops the longest unseen pictures beyond [`KEPT`].
    fn drop_old_pictures(&mut self, pass: u64) {
        let Some(extra) = self.access.pictures.entries.len().checked_sub(KEPT) else {
            return;
        };
        let mut old: Vec<(u64, Picture)> = self
            .access
            .pictures
            .entries
            .iter()
            .filter(|(_, e)| e.used != pass && !matches!(e.state, State::Loading))
            .map(|(of, e)| (e.used, *of))
            .collect();
        old.sort_unstable_by_key(|(used, _)| *used);
        for (_, of) in old.into_iter().take(extra) {
            self.access.pictures.entries.remove(&of);
            match of {
                Picture::User(user) => drop(self.faces.remove(&user)),
                Picture::Place(place) => drop(self.access.pictures.icons.remove(&place)),
            }
        }
    }
}

/// The bytes are not trusted: PNG only, and limited before anything is decoded.
pub(crate) fn decode(bytes: &[u8]) -> Option<ColorImage> {
    let limits = png::Limits {
        bytes: LARGEST_DECODE,
    };
    let mut decoder = png::Decoder::new_with_limits(std::io::Cursor::new(bytes), limits);
    decoder.set_transformations(png::Transformations::normalize_to_color8());
    let header = decoder.read_header_info().ok()?;
    let sides = 1..=LARGEST_SIDE;
    if !sides.contains(&header.width) || !sides.contains(&header.height) {
        return None;
    }
    let mut reader = decoder.read_info().ok()?;
    let mut pixels = vec![0; reader.output_buffer_size()?];
    let frame = reader.next_frame(&mut pixels).ok()?;
    let pixels = pixels.get(..frame.buffer_size())?;
    let rgba: Vec<u8> = pixels
        .chunks_exact(frame.color_type.samples())
        .flat_map(|p| match *p {
            [l] => [l, l, l, 255],
            [l, a] => [l, l, l, a],
            [r, g, b] => [r, g, b, 255],
            [r, g, b, a, ..] => [r, g, b, a],
            [] => [0; 4],
        })
        .collect();
    let size = [frame.width as usize, frame.height as usize];
    (rgba.len() == size[0] * size[1] * 4).then(|| ColorImage::from_rgba_unmultiplied(size, &rgba))
}

fn grey(image: &ColorImage) -> ColorImage {
    let pixels = image.pixels().iter().map(|p| {
        // Premultiplied, so the weights can be applied as they are.
        let l = 0.2126 * f32::from(p.r()) + 0.7152 * f32::from(p.g()) + 0.0722 * f32::from(p.b());
        let l = l.round() as u8;
        Color32::from_rgba_premultiplied(l, l, l, p.a())
    });
    ColorImage::new(image.resolution(), pixels.collect())
}
