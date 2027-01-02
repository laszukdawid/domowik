use domowik_renderer::{
    gl_to_webgpu_depth, Instance, RenderOptions, Renderer, SurfaceFinish, SurfaceFinishPattern,
    MAX_EDGE,
};
use wasm_bindgen::prelude::*;

fn map_wire_finish(f: &domowik_scene_wire::SurfaceFinish) -> SurfaceFinish {
    SurfaceFinish {
        pattern: match f.pattern {
            domowik_scene_wire::SurfaceFinishPattern::Solid => SurfaceFinishPattern::Solid,
            domowik_scene_wire::SurfaceFinishPattern::CeramicTile => {
                SurfaceFinishPattern::CeramicTile
            }
            domowik_scene_wire::SurfaceFinishPattern::MosaicLinear => {
                SurfaceFinishPattern::MosaicLinear
            }
            domowik_scene_wire::SurfaceFinishPattern::GraniteSpeckled => {
                SurfaceFinishPattern::GraniteSpeckled
            }
            domowik_scene_wire::SurfaceFinishPattern::WoodPlank => SurfaceFinishPattern::WoodPlank,
        },
        module_m: f.module_m,
        grout_m: f.grout_m,
        grout_color: f.grout_color,
        secondary_color: f.secondary_color,
        rotation_rad: f.rotation_rad,
        roughness: f.roughness,
        seed: f.seed,
        floor_top_only: f.floor_top_only,
        uv_origin: f.uv_origin,
        uv_u_axis: f.uv_u_axis,
        uv_v_axis: f.uv_v_axis,
    }
}

/// One canvas, one device, one shared renderer.
#[wasm_bindgen]
pub struct WebRenderer {
    renderer: Renderer,
    surface: wgpu::Surface<'static>,
    config: wgpu::SurfaceConfiguration,
    configured: bool,
}

#[wasm_bindgen]
impl WebRenderer {
    /// Creates a renderer drawing into `canvas`, preferring WebGPU and falling
    /// back to WebGL2 when the browser has no WebGPU adapter. Rejects when
    /// neither backend can supply an adapter and device.
    pub async fn create(canvas: web_sys::HtmlCanvasElement) -> Result<WebRenderer, JsError> {
        // Probe WebGPU adapter availability BEFORE touching `canvas`: calling
        // `canvas.getContext('webgpu')` locks the canvas to WebGPU even when
        // `navigator.gpu.requestAdapter()` later returns null (common on Linux
        // Chromium without Vulkan), which would otherwise block WebGL2 on the
        // same canvas.
        match Self::create_webgpu(canvas.clone()).await {
            Ok(renderer) => Ok(renderer),
            Err(webgpu_error) => Self::create_webgl(canvas).await.map_err(|webgl_error| {
                JsError::new(&format!(
                    "no 3D adapter (WebGPU: {webgpu_error}; WebGL2: {webgl_error})"
                ))
            }),
        }
    }

    async fn create_webgpu(canvas: web_sys::HtmlCanvasElement) -> Result<WebRenderer, String> {
        let instance = wgpu::Instance::new(wgpu::InstanceDescriptor {
            backends: wgpu::Backends::BROWSER_WEBGPU,
            ..wgpu::InstanceDescriptor::new_without_display_handle()
        });
        let adapter = instance
            .request_adapter(&wgpu::RequestAdapterOptions {
                power_preference: wgpu::PowerPreference::HighPerformance,
                compatible_surface: None,
                ..Default::default()
            })
            .await
            .map_err(|e| format!("no WebGPU adapter: {e}"))?;
        let surface = instance
            .create_surface(wgpu::SurfaceTarget::Canvas(canvas))
            .map_err(|e| format!("WebGPU canvas surface: {e}"))?;
        if !adapter.is_surface_supported(&surface) {
            return Err("WebGPU adapter does not support canvas surface".to_owned());
        }
        Self::finish_create(adapter, surface, "WebGPU").await
    }

    async fn create_webgl(canvas: web_sys::HtmlCanvasElement) -> Result<WebRenderer, String> {
        let instance = wgpu::Instance::new(wgpu::InstanceDescriptor {
            backends: wgpu::Backends::GL,
            ..wgpu::InstanceDescriptor::new_without_display_handle()
        });
        let surface = instance
            .create_surface(wgpu::SurfaceTarget::Canvas(canvas))
            .map_err(|e| format!("WebGL2 canvas surface: {e}"))?;
        let adapter = instance
            .request_adapter(&wgpu::RequestAdapterOptions {
                power_preference: wgpu::PowerPreference::HighPerformance,
                compatible_surface: Some(&surface),
                ..Default::default()
            })
            .await
            .map_err(|e| format!("no WebGL2 adapter: {e}"))?;
        Self::finish_create(adapter, surface, "WebGL2").await
    }

    async fn finish_create(
        adapter: wgpu::Adapter,
        surface: wgpu::Surface<'static>,
        backend_label: &str,
    ) -> Result<WebRenderer, String> {
        let info = adapter.get_info();
        let (device, queue) = adapter
            .request_device(&wgpu::DeviceDescriptor {
                label: Some("domowik-3d"),
                required_limits: wgpu::Limits::downlevel_webgl2_defaults()
                    .using_resolution(adapter.limits()),
                ..Default::default()
            })
            .await
            .map_err(|e| format!("{backend_label} device: {e}"))?;
        // The canvas's preferred format, made non-sRGB to match the shader's
        // output values on every presenter.
        let capabilities = surface.get_capabilities(&adapter);
        let format = capabilities
            .formats
            .iter()
            .copied()
            .find(|f| {
                matches!(
                    f,
                    wgpu::TextureFormat::Bgra8Unorm | wgpu::TextureFormat::Rgba8Unorm
                )
            })
            .ok_or_else(|| "the canvas offers no 8-bit RGBA/BGRA format".to_owned())?;
        let alpha_mode = if capabilities
            .alpha_modes
            .contains(&wgpu::CompositeAlphaMode::Opaque)
        {
            wgpu::CompositeAlphaMode::Opaque
        } else {
            wgpu::CompositeAlphaMode::Auto
        };
        let config = wgpu::SurfaceConfiguration {
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT,
            format,
            color_space: wgpu::SurfaceColorSpace::Auto,
            width: 1,
            height: 1,
            present_mode: wgpu::PresentMode::Fifo,
            desired_maximum_frame_latency: 2,
            alpha_mode,
            view_formats: vec![],
        };
        // Browsers may withhold adapter details for privacy.
        let name = match info.name.as_str() {
            "" => format!("{backend_label} adapter"),
            named => format!("{named} ({backend_label})"),
        };
        Ok(WebRenderer {
            renderer: Renderer::with_device(device, queue, name, format),
            surface,
            config,
            configured: false,
        })
    }

    /// Replaces the scene with a `domowik-scene-wire` frame and returns its
    /// summary JSON (`originMm`, `center`, `radius`, `diagnostics`, extras).
    #[wasm_bindgen(js_name = setScene)]
    pub fn set_scene(&mut self, frame: &[u8]) -> Result<String, JsError> {
        let frame = domowik_scene_wire::decode(frame).map_err(|e| JsError::new(&e))?;
        let resident = self.renderer.resident_mesh_keys();
        if let Err(missing) = frame.validate_resident_keys(&resident) {
            return Err(JsError::new(&format!(
                "instance references unknown mesh {}",
                missing.join(", ")
            )));
        }
        let instances: Vec<Instance> = crate::instances(&frame)
            .into_iter()
            .map(|p| Instance {
                mesh: p.mesh,
                matrix: p.matrix,
                normal_matrix: p.normal_matrix,
                color: p.color,
                transparent: p.transparent,
            })
            .collect();
        let instance_only = frame.is_instance_only();
        let finishes: Vec<(&str, SurfaceFinish)> = if instance_only {
            Vec::new()
        } else {
            frame
                .finishes
                .iter()
                .filter(|(k, _)| !frame.resident_meshes.contains(*k))
                .map(|(k, f)| (k.as_str(), map_wire_finish(f)))
                .collect()
        };
        self.renderer
            .set_scene_with_materials_and_finishes(
                frame.incoming_meshes(),
                &instances,
                frame
                    .textures
                    .iter()
                    .filter(|(k, _)| !instance_only && !frame.resident_meshes.contains(*k))
                    .map(|(key, t)| {
                        (
                            key.as_str(),
                            domowik_renderer::TextureData {
                                width: t.width,
                                height: t.height,
                                layers: t.layers,
                                rgba: &t.rgba,
                                coordinates: &t.coordinates,
                            },
                        )
                    }),
                frame
                    .materials
                    .iter()
                    .filter(|(k, _)| !instance_only && !frame.resident_meshes.contains(*k))
                    .map(|(key, bytes)| (key.as_str(), bytes.as_slice())),
                finishes.iter().map(|(k, f)| (*k, f)),
            )
            .map_err(|e| JsError::new(&e))?;
        Ok(crate::scene_summary(&frame))
    }

    /// Updates quality/shading flags (`shadowsEnabled`, `finishDetail`, `specularEnabled`).
    #[wasm_bindgen(js_name = setRenderOptions)]
    pub fn set_render_options(
        &mut self,
        shadows_enabled: bool,
        finish_detail: u8,
        specular_enabled: bool,
    ) {
        self.renderer.set_render_options(RenderOptions {
            shadows_enabled,
            finish_detail: finish_detail.min(2),
            specular_enabled,
        });
    }

    /// Returns the JSON array of mesh keys currently resident on this GPU device,
    /// enabling resident-resource omission (`PERF-05`) on subsequent scene frames.
    #[wasm_bindgen(js_name = residentMeshes)]
    pub fn resident_meshes(&self) -> String {
        let keys: Vec<String> = self.renderer.resident_mesh_keys().into_iter().collect();
        serde_json::to_string(&keys).unwrap_or_else(|_| "[]".to_owned())
    }

    /// Releases resident scene meshes, textures and depth targets and marks the
    /// canvas surface for reconfiguration on the next frame.
    pub fn reset(&mut self) {
        self.renderer.reset();
        self.configured = false;
    }

    /// Draws one frame of `width` × `height` device pixels with `camera`, a
    /// column-major GL-depth clip-from-world matrix, and presents it.
    pub fn render(&mut self, camera: &[f32], width: u32, height: u32) -> Result<(), JsError> {
        let camera: [f32; 16] = camera
            .try_into()
            .map_err(|_| JsError::new("the camera must be 16 floats"))?;
        let (width, height) = (width.clamp(1, MAX_EDGE), height.clamp(1, MAX_EDGE));
        if !self.configured || self.config.width != width || self.config.height != height {
            self.config.width = width;
            self.config.height = height;
            self.surface.configure(self.renderer.device(), &self.config);
            self.configured = true;
        }
        let frame = match self.surface.get_current_texture() {
            wgpu::CurrentSurfaceTexture::Success(frame)
            | wgpu::CurrentSurfaceTexture::Suboptimal(frame) => frame,
            wgpu::CurrentSurfaceTexture::Lost => {
                self.configured = false;
                return Err(JsError::new(
                    "surface lost: GPU device or canvas context lost",
                ));
            }
            other => {
                // Outdated/timeout: reconfigure for the next frame.
                self.configured = false;
                return Err(JsError::new(&format!("no canvas frame: {other:?}")));
            }
        };
        let view = frame.texture.create_view(&Default::default());
        self.renderer
            .render(&view, width, height, &gl_to_webgpu_depth(camera))
            .map_err(|e| JsError::new(&e))?;
        self.renderer.queue().present(frame);
        Ok(())
    }

    /// The renderer's counters and last device error, as JSON.
    pub fn stats(&self) -> String {
        let s = self.renderer.stats();
        serde_json::json!({
            "frames": s.frames,
            "meshUploads": s.mesh_uploads,
            "instanceUploads": s.instance_uploads,
            "sceneUpdates": s.scene_updates,
            "shadowPasses": s.shadow_passes,
            "shadowMapDirty": s.shadow_map_dirty,
            "triangles": s.triangles,
            "drawCalls": s.draw_calls,
            "adapter": s.adapter,
            "error": s.error,
            "format": format!("{:?}", self.config.format),
        })
        .to_string()
    }
}
