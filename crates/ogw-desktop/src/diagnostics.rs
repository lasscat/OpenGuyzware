use std::path::PathBuf;

use ogw_engine::DiagnosticConfig;
use wgpu::{TextureFormat, TextureUsages};

#[derive(clap::Args)]
pub struct DiagnosticArgs {
    /// Append diagnostics to this file (.jsonl for structured events). Overrides OGW_LOG_FILE.
    #[arg(long)]
    log_file: Option<PathBuf>,
    /// Minimum diagnostic level. Overrides OGW_LOG.
    #[arg(long, value_parser = ["trace", "debug", "info", "warn", "error"])]
    log_level: Option<String>,
    /// Trace VM instructions, variable writes and branches (also OGW_TRACE_VM=1)
    #[arg(long)]
    trace_vm: bool,
    /// Show the runtime inspector on launch (F10 toggles it, F11 saves a snapshot)
    #[arg(long)]
    pub debug_hud: bool,
}

impl DiagnosticArgs {
    pub fn config(&self) -> DiagnosticConfig {
        let level = std::env::var("OGW_LOG").ok().filter(|_| !self.trace_vm);
        DiagnosticConfig::from_values(
            self.log_level.as_deref().or(level.as_deref()),
            self.log_file.clone().or_else(|| {
                std::env::var_os("OGW_LOG_FILE")
                    .filter(|p| !p.is_empty())
                    .map(PathBuf::from)
            }),
            self.trace_vm || std::env::var("OGW_TRACE_VM").is_ok_and(|s| s == "1"),
        )
    }
}

// Some swap chains do not permit readback. For those, render both the game and
// egui into a single readable texture, then blit that frame to the surface.
pub fn capture_target(device: &wgpu::Device, surface: &wgpu::Texture) -> Option<wgpu::Texture> {
    if surface.usage().contains(TextureUsages::COPY_SRC) && rgba_or_bgra(surface.format()) {
        return None;
    }
    Some(device.create_texture(&wgpu::TextureDescriptor {
        label: Some("ogw-snapshot-target"),
        size: surface.size(),
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format: surface.format(),
        usage: TextureUsages::RENDER_ATTACHMENT
            | TextureUsages::TEXTURE_BINDING
            | TextureUsages::COPY_SRC,
        view_formats: &[],
    }))
}

fn rgba_or_bgra(format: TextureFormat) -> bool {
    matches!(
        format.remove_srgb_suffix(),
        TextureFormat::Rgba8Unorm | TextureFormat::Bgra8Unorm
    )
}

pub struct Readback {
    staging: wgpu::Buffer,
    width: u32,
    height: u32,
    stride: u32,
    bgra: bool,
}

impl Readback {
    pub fn record(
        device: &wgpu::Device,
        encoder: &mut wgpu::CommandEncoder,
        surface: &wgpu::Texture,
        offscreen: Option<&wgpu::Texture>,
    ) -> Self {
        let source = offscreen.unwrap_or(surface);
        if offscreen.is_some() {
            wgpu::util::TextureBlitter::new(device, surface.format()).copy(
                device,
                encoder,
                &source.create_view(&Default::default()),
                &surface.create_view(&Default::default()),
            );
        }
        Self::record_texture(device, encoder, source)
    }

    pub fn record_texture(
        device: &wgpu::Device,
        encoder: &mut wgpu::CommandEncoder,
        source: &wgpu::Texture,
    ) -> Self {
        // Convert high bit depth swap chain formats before copying to the CPU.
        let converted;
        let source = if rgba_or_bgra(source.format()) {
            source
        } else {
            let format = TextureFormat::Rgba8UnormSrgb;
            converted = device.create_texture(&wgpu::TextureDescriptor {
                label: Some("ogw-snapshot-rgba"),
                size: source.size(),
                mip_level_count: 1,
                sample_count: 1,
                dimension: wgpu::TextureDimension::D2,
                format,
                usage: TextureUsages::RENDER_ATTACHMENT | TextureUsages::COPY_SRC,
                view_formats: &[],
            });
            wgpu::util::TextureBlitter::new(device, format).copy(
                device,
                encoder,
                &source.create_view(&Default::default()),
                &converted.create_view(&Default::default()),
            );
            &converted
        };
        let width = source.width();
        let height = source.height();
        let align = wgpu::COPY_BYTES_PER_ROW_ALIGNMENT;
        let stride = (width * 4).div_ceil(align) * align;
        let staging = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("ogw-snapshot-staging"),
            size: u64::from(stride) * u64::from(height),
            usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
            mapped_at_creation: false,
        });
        encoder.copy_texture_to_buffer(
            source.as_image_copy(),
            wgpu::TexelCopyBufferInfo {
                buffer: &staging,
                layout: wgpu::TexelCopyBufferLayout {
                    offset: 0,
                    bytes_per_row: Some(stride),
                    rows_per_image: None,
                },
            },
            source.size(),
        );
        Self {
            staging,
            width,
            height,
            stride,
            bgra: source.format().remove_srgb_suffix() == TextureFormat::Bgra8Unorm,
        }
    }

    pub fn png(self, device: &wgpu::Device) -> Result<Vec<u8>, Box<dyn std::error::Error>> {
        let slice = self.staging.slice(..);
        let (tx, rx) = std::sync::mpsc::channel();
        slice.map_async(wgpu::MapMode::Read, move |result| {
            let _ = tx.send(result);
        });
        device.poll(wgpu::Maintain::Wait);
        rx.recv()??;
        let mapped = slice.get_mapped_range();
        let mut rgba = Vec::with_capacity(self.width as usize * self.height as usize * 4);
        for row in mapped.chunks_exact(self.stride as usize) {
            rgba.extend_from_slice(&row[..self.width as usize * 4]);
        }
        drop(mapped);
        self.staging.unmap();
        if self.bgra {
            for pixel in rgba.as_chunks_mut::<4>().0 {
                pixel.swap(0, 2);
            }
        }
        Ok(ogw_gfx::encode_png_rgba(self.width, self.height, &rgba)?)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use clap::Parser;
    use ogw_engine::DiagnosticSeverity;

    #[test]
    fn launch_flags_override_environment() {
        for (level, severity) in [
            ("trace", DiagnosticSeverity::Trace),
            ("debug", DiagnosticSeverity::Trace),
            ("info", DiagnosticSeverity::Info),
            ("warn", DiagnosticSeverity::Warn),
            ("error", DiagnosticSeverity::Error),
        ] {
            let args = crate::Args::try_parse_from([
                "ogw-desktop",
                "--debug-hud",
                "--log-level",
                level,
                "--log-file",
                "run.jsonl",
                "--trace-vm",
            ])
            .unwrap();
            let config = args.diagnostics.config();
            assert!(args.diagnostics.debug_hud && config.trace_vm && config.jsonl_format);
            assert_eq!(config.min_level, severity);
            assert_eq!(config.log_file, Some(PathBuf::from("run.jsonl")));
        }
        assert!(crate::Args::try_parse_from(["ogw-desktop", "--log-level", "unknown"]).is_err());
    }

    #[test]
    fn refuses_to_append_diagnostics_to_either_disc() {
        for path in ["first.iso", "second.iso"] {
            let args = crate::Args::try_parse_from([
                "ogw-desktop",
                "first.iso",
                "--play",
                "--disc2",
                "second.iso",
                "--log-file",
                path,
            ])
            .unwrap();
            let err = crate::VnSession::open(
                args.path.as_deref().unwrap(),
                args.disc2.as_ref(),
                &[],
                false,
                None,
                None,
                None,
                crate::UiLaunchOverrides::default(),
                &args.diagnostics,
            )
            .err()
            .unwrap();
            assert!(err.to_string().contains("conflicts with input"));
        }
    }

    #[test]
    fn captures_scene_and_ui_with_and_without_surface_copy() {
        let instance = wgpu::Instance::default();
        let Some(adapter) = pollster::block_on(instance.request_adapter(&Default::default()))
        else {
            eprintln!("Skipping GPU readback test without a wgpu adapter");
            return;
        };
        let (device, queue) =
            pollster::block_on(adapter.request_device(&Default::default(), None)).unwrap();
        // Deliberately unaligned width exercises padding removal. Paint an opaque red
        // egui bar over a blue clear, as in the two-pass playable frame.
        let size = wgpu::Extent3d {
            width: 65,
            height: 32,
            depth_or_array_layers: 1,
        };
        for (format, copy) in [
            (TextureFormat::Bgra8UnormSrgb, true),
            (TextureFormat::Rgba8UnormSrgb, false),
        ] {
            let texture = device.create_texture(&wgpu::TextureDescriptor {
                label: None,
                size,
                mip_level_count: 1,
                sample_count: 1,
                dimension: wgpu::TextureDimension::D2,
                format,
                usage: TextureUsages::RENDER_ATTACHMENT
                    | if copy {
                        TextureUsages::COPY_SRC
                    } else {
                        TextureUsages::empty()
                    },
                view_formats: &[],
            });
            let offscreen = capture_target(&device, &texture);
            assert_eq!(offscreen.is_none(), copy);
            let view = offscreen
                .as_ref()
                .unwrap_or(&texture)
                .create_view(&Default::default());
            let mut encoder = device.create_command_encoder(&Default::default());
            let mut renderer = egui_wgpu::Renderer::new(&device, format, None, 1, false);
            let ctx = egui::Context::default();
            let output = ctx.run(Default::default(), |ctx| {
                ctx.debug_painter().rect_filled(
                    egui::Rect::from_min_max(egui::pos2(0., 0.), egui::pos2(65., 16.)),
                    0.,
                    egui::Color32::RED,
                );
            });
            for (id, delta) in output.textures_delta.set {
                renderer.update_texture(&device, &queue, id, &delta);
            }
            let tris = ctx.tessellate(output.shapes, 1.);
            let screen = egui_wgpu::ScreenDescriptor {
                size_in_pixels: [size.width, size.height],
                pixels_per_point: 1.,
            };
            renderer.update_buffers(&device, &queue, &mut encoder, &tris, &screen);
            {
                let mut pass = encoder
                    .begin_render_pass(&wgpu::RenderPassDescriptor {
                        color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                            view: &view,
                            resolve_target: None,
                            ops: wgpu::Operations {
                                load: wgpu::LoadOp::Clear(wgpu::Color::BLUE),
                                store: wgpu::StoreOp::Store,
                            },
                        })],
                        ..Default::default()
                    })
                    .forget_lifetime();
                renderer.render(&mut pass, &tris, &screen);
            }
            let capture = Readback::record(&device, &mut encoder, &texture, offscreen.as_ref());
            queue.submit(Some(encoder.finish()));
            let image = ogw_gfx::decode_png_rgba(&capture.png(&device).unwrap()).unwrap();
            assert_eq!((image.width, image.height), (size.width, size.height));
            let pixel = |y: usize| &image.rgba[(65 * y + 32) * 4..(65 * y + 33) * 4];
            assert_eq!(pixel(8), [255, 0, 0, 255]);
            assert_eq!(pixel(24), [0, 0, 255, 255]);
        }
    }
}
