use std::hash::{DefaultHasher, Hash, Hasher};

/// A decoded picture, its colours multiplied by their alpha.
pub struct Pixels {
    pub width: u32,
    pub height: u32,
    pub rgba: Vec<u8>,
    pub opaque: bool,
    /// An art wash's grid, as [`wash`](crate::wash) reads it, which the GPU draws out to the wash.
    pub wash: bool,
}

impl Pixels {
    pub fn clear((width, height): (u32, u32)) -> Self {
        Self {
            width,
            height,
            rgba: vec![0; width as usize * height as usize * 4],
            opaque: false,
            wash: false,
        }
    }
}

/// How a picture is blurred: by `sigma`, in pixels of the size it is drawn at, into `room` around it on each
/// side, as shares of its width and height.
#[derive(Clone, Copy, Default, PartialEq)]
pub struct Blur {
    pub sigma: f32,
    pub room: [f32; 2],
}

impl Blur {
    pub const NONE: Self = Self {
        sigma: 0.0,
        room: [0.0; 2],
    };

    pub fn is_blurred(&self) -> bool {
        self.sigma > 0.0
    }

    pub fn key(&self) -> u64 {
        let mut hasher = DefaultHasher::new();
        (self.sigma.to_bits(), self.room.map(f32::to_bits)).hash(&mut hasher);
        hasher.finish()
    }
}

/// Where the painter gets pictures that the scene only knows the key of.
pub trait Pictures {
    /// The picture, once it is decoded at about the size it is drawn at.
    fn take(&self, key: u64, size: (u32, u32), blur: Blur) -> Option<Pixels>;
}

/// A picture as the scene names it. Those the host decodes have a key for their data.
pub(crate) fn id_of(data: &peniko::Blob<u8>) -> u64 {
    key_of(data.data()).map_or(data.id(), hosted_id)
}

const HOSTED: u64 = 1 << 63;

pub(crate) fn hosted_id(key: u64) -> u64 {
    key | HOSTED
}

/// For what a frame draws to a texture first.
pub(crate) fn flat_id(index: usize) -> u64 {
    HOSTED >> 1 | index as u64
}

/// A blurred picture is another one to the GPU.
pub(crate) fn blurred_id(id: u64, blur: Blur) -> u64 {
    match blur.is_blurred() {
        true => id ^ (blur.key() & !HOSTED),
        false => id,
    }
}

pub(crate) fn key_of(data: &[u8]) -> Option<u64> {
    Some(u64::from_le_bytes(data.try_into().ok()?))
}

/// Copied only when some of it is see-through.
pub(crate) fn premultiplied(data: &[u8]) -> std::borrow::Cow<'_, [u8]> {
    if data.as_chunks::<4>().0.iter().all(|p| p[3] == 255) {
        return data.into();
    }
    let mut out = data.to_vec();
    for p in out.as_chunks_mut::<4>().0 {
        let a = p[3] as u32;
        for c in &mut p[..3] {
            *c = ((*c as u32 * a + 127) / 255) as u8;
        }
    }
    out.into()
}
