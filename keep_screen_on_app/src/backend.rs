use std::collections::HashMap;
use std::num::NonZeroU32;
use std::rc::Rc;
use std::time::{Duration, Instant};

use dream_soft_render::{ClipRect, Color, Mesh, SoftwareRenderer, TextureId, Vertex};
use egui::{ClippedPrimitive, ViewportCommand, epaint::Primitive};
use softbuffer::{Context, Surface};
use winit::application::ApplicationHandler;
use winit::event::WindowEvent;
use winit::event_loop::{ActiveEventLoop, ControlFlow, EventLoop};
use winit::window::{Window, WindowId};

use crate::app::App;

pub struct Backend;

pub type AppCreator = Box<dyn FnOnce(&egui::Context) -> Box<dyn App + 'static>>;

impl Backend {
    pub fn new() -> Self {
        Self
    }

    pub fn run(
        &mut self,
        viewport_builder: egui::ViewportBuilder,
        create_app: AppCreator,
    ) -> Result<(), anyhow::Error> {
        let egui_context = egui::Context::default();

        let app = create_app(&egui_context);

        let mut runner = EventLoopRunner {
            egui_context,
            viewport_builder,
            app,
            active_window: None,
            renderer: SoftwareRenderer::default(),
            texture_ids: HashMap::new(),
            repaint_at: None,
        };

        let event_loop = EventLoop::new()?;

        event_loop.set_control_flow(ControlFlow::Wait);
        event_loop.run_app(&mut runner)?;

        Ok(())
    }
}

struct ActiveWindow {
    window: Rc<Window>,
    window_surface: Surface<Rc<Window>, Rc<Window>>,
    egui_winit_state: egui_winit::State,
}

struct EventLoopRunner {
    egui_context: egui::Context,
    viewport_builder: egui::ViewportBuilder,
    app: Box<dyn App + 'static>,
    active_window: Option<ActiveWindow>,
    renderer: SoftwareRenderer,
    texture_ids: HashMap<egui::TextureId, TextureId>,
    repaint_at: Option<Instant>,
}

impl EventLoopRunner {
    fn render_frame(&mut self, event_loop: &ActiveEventLoop) {
        let Some(active) = self.active_window.as_mut() else {
            return;
        };

        let size = active.window.inner_size();

        let (Some(w_nz), Some(h_nz)) = (NonZeroU32::new(size.width), NonZeroU32::new(size.height)) else {
            return;
        };

        if active.window_surface.resize(w_nz, h_nz).is_err() {
            return;
        }

        let egui_input = active.egui_winit_state.take_egui_input(&active.window);

        let mut frame_output = self
            .egui_context
            .run_ui(egui_input, |ui| self.app.ui(ui, &active.window));

        let pixels_per_point = frame_output.pixels_per_point;

        active
            .egui_winit_state
            .handle_platform_output(&active.window, frame_output.platform_output);

        if let Some(root_viewport) = frame_output.viewport_output.get(&egui::ViewportId::ROOT) {
            Self::apply_window_commands(&root_viewport.commands, &active.window, event_loop);

            match root_viewport.repaint_delay {
                Duration::ZERO => {
                    self.repaint_at = None;

                    active.window.request_redraw();
                },
                Duration::MAX => {
                    self.repaint_at = None;
                },
                delay => {
                    self.repaint_at = Instant::now().checked_add(delay);
                }
            }
        }

        let textures_to_free = Self::upload_textures(
            &mut self.renderer,
            &mut self.texture_ids,
            &mut frame_output.textures_delta,
        );

        let primitives = self
            .egui_context
            .tessellate(frame_output.shapes, pixels_per_point);

        match self.renderer.begin_frame(size.width as usize, size.height as usize) {
            Ok(mut frame) => {
                frame.clear(Color::BLACK);

                Self::draw_primitives(&mut frame, &self.texture_ids, primitives, pixels_per_point);

                if let Ok(mut surface_buffer) = active.window_surface.buffer_mut() {
                    for (target_pixel, &[red, green, blue, _alpha]) in surface_buffer
                        .iter_mut()
                        .zip(frame.surface().pixels.as_chunks::<4>().0)
                    {
                        *target_pixel = u32::from_be_bytes([0, red, green, blue]);
                    }

                    let _ = surface_buffer.present();
                }
            },
            Err(err) => eprintln!("Failed to begin software render frame: {err}"),
        }

        Self::free_textures(&mut self.renderer, &mut self.texture_ids, textures_to_free);
    }

    fn draw_primitives(
        frame: &mut dream_soft_render::Frame<'_>,
        texture_ids: &HashMap<egui::TextureId, TextureId>,
        primitives: Vec<ClippedPrimitive>,
        pixels_per_point: f32,
    ) {
        let mut vertices = Vec::new();

        for clipped in primitives {
            let Primitive::Mesh(mesh) = clipped.primitive else {
                continue;
            };

            let clip = ClipRect::new(
                (clipped.clip_rect.min.x * pixels_per_point).floor().max(0.0) as u32,
                (clipped.clip_rect.min.y * pixels_per_point).floor().max(0.0) as u32,
                (clipped.clip_rect.max.x * pixels_per_point).ceil().max(0.0) as u32,
                (clipped.clip_rect.max.y * pixels_per_point).ceil().max(0.0) as u32,
            );

            vertices.clear();

            vertices.extend(mesh.vertices.iter().map(|v| {
                let [r, g, b, a] = v.color.to_array();

                Vertex::new(
                    [v.pos.x * pixels_per_point, v.pos.y * pixels_per_point],
                    [v.uv.x, v.uv.y],
                    Color::from_rgba_premultiplied(r, g, b, a),
                )
            }));

            if let Err(err) = frame.mesh(
                Mesh {
                    vertices: &vertices,
                    indices: &mesh.indices,
                    texture: texture_ids.get(&mesh.texture_id).copied(),
                },
                clip,
            ) {
                eprintln!("Failed to render mesh: {err}");
            }
        }
    }

    fn upload_textures(
        renderer: &mut SoftwareRenderer,
        texture_ids: &mut HashMap<egui::TextureId, TextureId>,
        textures_delta: &mut egui::TexturesDelta,
    ) -> Vec<egui::TextureId> {
        for (egui_id, image_deltas) in &textures_delta.set {
            for image_delta in image_deltas {
                let egui::ImageData::Color(image) = &image_delta.image;

                let pixels: Vec<u8> = image
                    .pixels()
                    .iter()
                    .flat_map(|pixel| pixel.to_array())
                    .collect();

                if let Some([x, y]) = image_delta.pos {
                    if let Some(&texture_id) = texture_ids.get(egui_id)
                        && let Err(err) = renderer.update_texture(
                            texture_id,
                            x,
                            y,
                            image.width(),
                            image.height(),
                            &pixels,
                        )
                    {
                        eprintln!("Failed to update texture {egui_id:?}: {err}");
                    }
                } else {
                    if let Some(old_id) = texture_ids.remove(egui_id)
                        && let Err(err) = renderer.free_texture(old_id) {
                        eprintln!("Failed to free replaced texture {egui_id:?}: {err}");
                    }

                    match renderer.create_texture(image.width(), image.height(), &pixels) {
                        Ok(new_id) => {
                            texture_ids.insert(*egui_id, new_id);
                        },
                        Err(err) => eprintln!("Failed to create texture {egui_id:?}: {err}"),
                    }
                }
            }
        }

        let textures_to_free = textures_delta.free.drain().collect();

        textures_delta.clear();

        textures_to_free
    }

    fn free_textures(
        renderer: &mut SoftwareRenderer,
        texture_ids: &mut HashMap<egui::TextureId, TextureId>,
        textures_to_free: Vec<egui::TextureId>,
    ) {
        for egui_id in textures_to_free {
            if let Some(texture_id) = texture_ids.remove(&egui_id)
                && let Err(err) = renderer.free_texture(texture_id) {
                eprintln!("Failed to free texture {egui_id:?}: {err}");
            }
        }
    }

    fn apply_window_commands(
        commands: &[ViewportCommand],
        window: &Window,
        event_loop: &ActiveEventLoop,
    ) {
        for command in commands {
            match command {
                ViewportCommand::StartDrag if window.has_focus() => {
                    let _ = window.drag_window();
                },
                ViewportCommand::Minimized(minimized) => window.set_minimized(*minimized),
                ViewportCommand::Maximized(maximized) => window.set_maximized(*maximized),
                ViewportCommand::Close => event_loop.exit(),
                _ => {}
            }
        }
    }

    fn init_window(&self, event_loop: &ActiveEventLoop) -> anyhow::Result<ActiveWindow> {
        let window = Rc::new(egui_winit::create_window(
            &self.egui_context,
            event_loop,
            &self.viewport_builder,
        )?);

        window.set_theme(Some(winit::window::Theme::Dark));

        let softbuffer_context =
            Context::new(window.clone()).map_err(|err| anyhow::anyhow!("{err}"))?;

        let window_surface = Surface::new(&softbuffer_context, window.clone())
            .map_err(|err| anyhow::anyhow!("{err}"))?;

        let egui_winit_state = egui_winit::State::new(
            self.egui_context.clone(),
            egui::ViewportId::ROOT,
            &window,
            Some(window.scale_factor() as f32),
            Some(winit::window::Theme::Dark),
            None,
        );

        Ok(ActiveWindow {
            window,
            window_surface,
            egui_winit_state,
        })
    }
}

impl ApplicationHandler for EventLoopRunner {
    fn resumed(&mut self, event_loop: &ActiveEventLoop) {
        if self.active_window.is_some() {
            return;
        }

        match self.init_window(event_loop) {
            Ok(active_window) => {
                active_window.window.request_redraw();

                self.active_window = Some(active_window)
            },
            Err(_) => event_loop.exit(),
        }
    }

    fn window_event(&mut self, event_loop: &ActiveEventLoop, _: WindowId, event: WindowEvent) {
        let Some(active) = self.active_window.as_mut() else {
            return;
        };

        let mut needs_redraw = active
            .egui_winit_state
            .on_window_event(&active.window, &event)
            .repaint;

        match event {
            WindowEvent::CloseRequested => event_loop.exit(),
            WindowEvent::ScaleFactorChanged { .. } => needs_redraw = true,
            WindowEvent::RedrawRequested => {
                self.render_frame(event_loop);
                return;
            },
            _ => {}
        }

        if needs_redraw && let Some(active) = &self.active_window {
            active.window.request_redraw();
        }
    }

    fn about_to_wait(&mut self, event_loop: &ActiveEventLoop) {
        let now = Instant::now();

        match self.repaint_at {
            Some(deadline) if deadline <= now => {
                self.repaint_at = None;

                event_loop.set_control_flow(ControlFlow::Wait);

                if let Some(active) = &self.active_window {
                    active.window.request_redraw();
                }
            },
            Some(deadline) => event_loop.set_control_flow(ControlFlow::WaitUntil(deadline)),
            _ => event_loop.set_control_flow(ControlFlow::Wait),
        }
    }

    fn exiting(&mut self, _: &ActiveEventLoop) {
        self.app.on_exit();
    }
}
