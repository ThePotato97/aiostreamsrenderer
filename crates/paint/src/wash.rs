//! The last step of the AIOStreams art wash on the GPU: its grid of toned cells drawn out to the wash, mixed in
//! linear light and dithered. The host makes the grid, a picture marked [`Pixels::wash`](crate::Pixels).
use crate::gl::{Texels, bytes_of, fill, program, texture};
use glow::HasContext;
use std::path::Path;

pub const GRID: (u32, u32) = (96, 54);
pub const WASH: (u32, u32) = (320, 180);
/// Two texels a cell: 16 bits each of red and green, then of blue.
pub const GRID_TEXELS: (u32, u32) = (GRID.0 * 2, GRID.1);

const VERTEX: &str = include_str!("shaders/wash.vert");
const FRAGMENT: &str = include_str!("shaders/wash.frag");
const NOISE: usize = 64;
/// Past the units the other programs keep their textures on.
const NOISE_UNIT: u32 = 6;

pub struct Washing {
    program: glow::Program,
    corners: glow::VertexArray,
    noise: glow::Texture,
    framebuffer: glow::Framebuffer,
}

/// The app's tiled noise: its xorshift, two draws a value.
fn noise() -> Vec<u8> {
    let mut seed = 0x9e3779b9u32 as i32;
    let mut rand = || {
        seed ^= seed.wrapping_shl(13);
        seed ^= ((seed as u32) >> 17) as i32;
        seed ^= seed.wrapping_shl(5);
        (seed as u32) as f64 / 4294967296.0
    };
    let mut texels = Vec::with_capacity(NOISE * NOISE * 4);
    for _ in 0..NOISE * NOISE {
        for _ in 0..3 {
            let a = rand();
            let n = (a - rand()) as f32 as f64;
            texels.push(((n + 1.0) * 127.5).round() as u8);
        }
        texels.push(255);
    }
    texels
}

impl Washing {
    pub unsafe fn new(gl: &glow::Context, cache: Option<&Path>) -> Result<Self, String> {
        unsafe {
            let program = program(gl, VERTEX, FRAGMENT, &["aCorner"], cache)?;
            gl.use_program(Some(program));
            gl.uniform_1_i32(
                gl.get_uniform_location(program, "uNoise").as_ref(),
                NOISE_UNIT as i32,
            );
            let corners = gl.create_vertex_array()?;
            gl.bind_vertex_array(Some(corners));
            gl.bind_buffer(glow::ARRAY_BUFFER, Some(gl.create_buffer()?));
            let points: [f32; 6] = [0.0, 0.0, 2.0, 0.0, 0.0, 2.0];
            gl.buffer_data_u8_slice(glow::ARRAY_BUFFER, bytes_of(&points), glow::STATIC_DRAW);
            gl.enable_vertex_attrib_array(0);
            gl.vertex_attrib_pointer_f32(0, 2, glow::FLOAT, false, 0, 0);
            let noise_texture = texture(gl, Texels::Rgba, NOISE as u32, NOISE as u32)?;
            nearest(gl);
            fill(gl, 0, NOISE as u32, NOISE as u32, Texels::Rgba, &noise());
            Ok(Self {
                program,
                corners,
                noise: noise_texture,
                framebuffer: gl.create_framebuffer()?,
            })
        }
    }

    /// The wash of `grid`, as a new texture of [`WASH`]'s size. Leaves the screen bound, and blending on.
    pub unsafe fn draw(&self, gl: &glow::Context, grid: &[u8]) -> Option<glow::Texture> {
        let (gw, gh) = GRID_TEXELS;
        if grid.len() != (gw * gh * 4) as usize {
            return None;
        }
        unsafe {
            let cells = texture(gl, Texels::Rgba, gw, gh).ok()?;
            nearest(gl);
            fill(gl, 0, gw, gh, Texels::Rgba, grid);
            let Ok(out) = texture(gl, Texels::Rgba, WASH.0, WASH.1) else {
                gl.delete_texture(cells);
                return None;
            };
            gl.bind_framebuffer(glow::FRAMEBUFFER, Some(self.framebuffer));
            gl.framebuffer_texture_2d(
                glow::FRAMEBUFFER,
                glow::COLOR_ATTACHMENT0,
                glow::TEXTURE_2D,
                Some(out),
                0,
            );
            gl.active_texture(glow::TEXTURE0 + NOISE_UNIT);
            gl.bind_texture(glow::TEXTURE_2D, Some(self.noise));
            gl.active_texture(glow::TEXTURE0);
            gl.bind_texture(glow::TEXTURE_2D, Some(cells));
            gl.use_program(Some(self.program));
            gl.bind_vertex_array(Some(self.corners));
            gl.disable(glow::BLEND);
            gl.viewport(0, 0, WASH.0 as i32, WASH.1 as i32);
            gl.draw_arrays(glow::TRIANGLES, 0, 3);
            gl.enable(glow::BLEND);
            gl.framebuffer_texture_2d(
                glow::FRAMEBUFFER,
                glow::COLOR_ATTACHMENT0,
                glow::TEXTURE_2D,
                None,
                0,
            );
            gl.bind_framebuffer(glow::FRAMEBUFFER, None);
            gl.active_texture(glow::TEXTURE0 + NOISE_UNIT);
            gl.bind_texture(glow::TEXTURE_2D, None);
            gl.active_texture(glow::TEXTURE0);
            gl.bind_texture(glow::TEXTURE_2D, None);
            gl.delete_texture(cells);
            Some(out)
        }
    }
}

unsafe fn nearest(gl: &glow::Context) {
    for name in [glow::TEXTURE_MIN_FILTER, glow::TEXTURE_MAG_FILTER] {
        unsafe { gl.tex_parameter_i32(glow::TEXTURE_2D, name, glow::NEAREST as i32) };
    }
}
