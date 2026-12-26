//! The overlay as layer surfaces: above everything, fullscreen games
//! included, without the compositor treating it as a window.

use super::canvas::{Canvas, Size};
use super::gpu::{Gpu, Platform, Target};
use super::{Part, Wake, keys};
use crate::overlay::Overlay;
use egui::{Pos2, Vec2};
use smithay_client_toolkit::compositor::{CompositorHandler, CompositorState, FrameCallbackData, Region};
use smithay_client_toolkit::output::{OutputHandler, OutputState};
use smithay_client_toolkit::reexports::calloop::channel::{Channel, Event as ChannelEvent};
use smithay_client_toolkit::reexports::calloop::timer::{TimeoutAction, Timer};
use smithay_client_toolkit::reexports::calloop::{EventLoop, LoopHandle, RegistrationToken};
use smithay_client_toolkit::reexports::calloop_wayland_source::WaylandSource;
use smithay_client_toolkit::reexports::client::globals::registry_queue_init;
use smithay_client_toolkit::reexports::client::protocol::{wl_keyboard, wl_output, wl_pointer, wl_seat, wl_surface};
use smithay_client_toolkit::reexports::client::{Connection, Proxy, QueueHandle};
use smithay_client_toolkit::registry::{ProvidesRegistryState, RegistryState};
use smithay_client_toolkit::seat::keyboard::{KeyEvent, KeyboardHandler, Keysym, Modifiers, RawModifiers};
use smithay_client_toolkit::seat::pointer::{CursorIcon, PointerEvent, PointerEventKind, PointerHandler, ThemeSpec, ThemedPointer};
use smithay_client_toolkit::seat::{Capability, SeatHandler, SeatState};
use smithay_client_toolkit::shell::WaylandSurface;
use smithay_client_toolkit::shell::wlr_layer::{
    Anchor, KeyboardInteractivity, Layer, LayerShell, LayerShellHandler, LayerSurface, LayerSurfaceConfigure,
};
use smithay_client_toolkit::shm::{Shm, ShmHandler};
use smithay_client_toolkit::{delegate_registry, registry_handlers};
use std::rc::Rc;
use std::time::{Duration, Instant};
use wayland_egl::WlEglSurface;

/// A surface on screen. The fields are dropped in this order.
struct Window {
    target: Option<Target>,
    egl_window: Option<WlEglSurface>,
    layer: LayerSurface,
    /// In points. Unknown until the compositor has answered.
    size: Option<(u32, u32)>,
    scale: i32,
    /// The compositor has not asked for the next frame yet.
    waiting: bool,
}

struct View {
    canvas: Canvas,
    window: Option<Window>,
    /// Something changed that no input tells about.
    stale: bool,
    timer: Option<RegistrationToken>,
}

struct Shell {
    connection: Connection,
    queue: QueueHandle<Self>,
    events: LoopHandle<'static, Self>,
    registry: RegistryState,
    seats: SeatState,
    outputs: OutputState,
    compositor: CompositorState,
    layers: LayerShell,
    shm: Shm,
    keyboard: Option<wl_keyboard::WlKeyboard>,
    pointer: Option<ThemedPointer>,
    cursor: egui::CursorIcon,

    main: View,
    toast: View,
    gpu: Rc<Gpu>,
    overlay: Overlay,
    /// When the message came that opened the window being drawn first.
    asked_at: Option<Instant>,
    stop: bool,
}

pub(super) fn run(overlay: Overlay, wakes: Channel<Wake>) -> Result<(), String> {
    let connection = Connection::connect_to_env().map_err(|e| format!("no Wayland session: {}", e))?;
    let (globals, events) = registry_queue_init(&connection).map_err(|e| e.to_string())?;
    let queue = events.handle();
    let compositor = CompositorState::bind(&globals, &queue).map_err(|e| e.to_string())?;
    let layers = LayerShell::bind(&globals, &queue).map_err(|_| "this compositor has no layer shell".to_string())?;
    let shm = Shm::bind(&globals, &queue).map_err(|e| e.to_string())?;

    let gpu = Rc::new(unsafe { Gpu::new(Platform::Wayland, connection.backend().display_ptr() as *mut _)? });
    let view = || Canvas::new(&gpu, crate::overlay::prepare).map(|canvas| View { canvas, window: None, stale: false, timer: None });
    let (main, toast) = (view()?, view()?);

    let mut event_loop = EventLoop::try_new().map_err(|e| e.to_string())?;
    let handle = event_loop.handle();
    let mut shell = Shell {
        registry: RegistryState::new(&globals),
        seats: SeatState::new(&globals, &queue),
        outputs: OutputState::new(&globals, &queue),
        connection: connection.clone(),
        queue,
        events: handle.clone(),
        compositor,
        layers,
        shm,
        keyboard: None,
        pointer: None,
        cursor: egui::CursorIcon::Default,
        main,
        toast,
        gpu,
        overlay,
        asked_at: None,
        stop: false,
    };
    WaylandSource::new(connection, events).insert(handle.clone()).map_err(|e| e.to_string())?;
    handle
        .insert_source(wakes, |event, _, shell: &mut Shell| match event {
            ChannelEvent::Msg(wake) => {
                if let Wake::Message(_, at) = &wake {
                    shell.asked_at = Some(*at);
                }
                shell.stop |= shell.overlay.wake(wake);
                (shell.main.stale, shell.toast.stale) = (true, true);
            }
            ChannelEvent::Closed => shell.stop = true,
        })
        .map_err(|e| e.to_string())?;

    let signal = event_loop.get_signal();
    event_loop
        .run(None, &mut shell, |shell| {
            shell.settle();
            if shell.stop {
                signal.stop();
            }
        })
        .map_err(|e| format!("the connection to the compositor broke: {}", e))
}

impl Shell {
    fn view(&mut self, part: Part) -> &mut View {
        match part {
            Part::Main => &mut self.main,
            Part::Toast => &mut self.toast,
        }
    }

    fn part_of(&self, surface: &wl_surface::WlSurface) -> Option<Part> {
        let is = |view: &View| view.window.as_ref().is_some_and(|window| window.layer.wl_surface() == surface);
        if is(&self.main) {
            Some(Part::Main)
        } else {
            is(&self.toast).then_some(Part::Toast)
        }
    }

    /// Brings the screen in line with the overlay, once after every batch of
    /// events.
    fn settle(&mut self) {
        for part in [Part::Main, Part::Toast] {
            // Drawing can end what is drawn, so look again afterwards.
            for _ in 0..2 {
                let wanted = self.overlay.shows(part == Part::Toast);
                match (wanted, self.view(part).window.is_some()) {
                    (true, false) => self.open(part),
                    (false, true) => self.close(part),
                    _ => {}
                }
                self.draw_if_needed(part);
            }
        }
    }

    fn open(&mut self, part: Part) {
        let surface = self.compositor.create_surface(&self.queue);
        // No output: the compositor takes the one in use.
        let layer = self.layers.create_layer_surface(&self.queue, surface, Layer::Overlay, Some("scythe"), None);
        match part {
            Part::Main => {
                layer.set_anchor(Anchor::all());
                layer.set_exclusive_zone(-1);
                layer.set_keyboard_interactivity(KeyboardInteractivity::Exclusive);
            }
            Part::Toast => {
                let size = crate::overlay::TOAST_SIZE;
                layer.set_anchor(Anchor::TOP | Anchor::RIGHT);
                layer.set_margin(32, 0, 0, 0);
                layer.set_size(size.x as u32, size.y as u32);
                layer.set_keyboard_interactivity(KeyboardInteractivity::None);
                if let Ok(nothing) = Region::new(&self.compositor) {
                    layer.set_input_region(Some(nothing.wl_region()));
                }
            }
        }
        // Without a buffer: the compositor answers with the size.
        layer.commit();
        let window = Window { target: None, egl_window: None, layer, size: None, scale: 1, waiting: false };
        let view = self.view(part);
        view.canvas.clear_input();
        view.stale = true;
        view.window = Some(window);
    }

    fn close(&mut self, part: Part) {
        let events = self.events.clone();
        let view = self.view(part);
        view.window = None;
        view.stale = false;
        if let Some(timer) = view.timer.take() {
            events.remove(timer);
        }
        crate::overlay::return_memory();
    }

    fn draw_if_needed(&mut self, part: Part) {
        let view = self.view(part);
        let ready = view.window.as_ref().is_some_and(|window| window.size.is_some() && !window.waiting);
        if ready
            && (view.stale || view.canvas.has_input())
            && let Err(e) = self.draw(part)
        {
            eprintln!("The overlay cannot be drawn: {}", e);
            self.overlay.hide();
        }
    }

    fn draw(&mut self, part: Part) -> Result<(), String> {
        let (view, overlay) = match part {
            Part::Main => (&mut self.main, &mut self.overlay),
            Part::Toast => (&mut self.toast, &mut self.overlay),
        };
        let Some(window) = &mut view.window else { return Ok(()) };
        let Some((width, height)) = window.size else { return Ok(()) };
        let pixels = [width * window.scale as u32, height * window.scale as u32];
        let surface = window.layer.wl_surface().clone();

        match &window.egl_window {
            Some(egl_window) if egl_window.get_size() != (pixels[0] as i32, pixels[1] as i32) => {
                egl_window.resize(pixels[0] as i32, pixels[1] as i32, 0, 0);
            }
            Some(_) => {}
            None => {
                let egl_window = WlEglSurface::new(surface.id(), pixels[0] as i32, pixels[1] as i32).map_err(|e| e.to_string())?;
                window.target = Some(unsafe { self.gpu.target(egl_window.ptr() as *mut _)? });
                window.egl_window = Some(egl_window);
            }
        }
        let Some(target) = &window.target else { return Ok(()) };
        let _ = window.layer.set_buffer_scale(window.scale as u32);
        surface.frame(&self.queue, FrameCallbackData(surface.clone()));
        window.waiting = true;
        view.stale = false;

        if part == Part::Main {
            overlay.take_events().into_iter().for_each(|event| view.canvas.push(event));
        }
        let size = Size { pixels, scale: window.scale as f32 };
        let shown = view.canvas.draw(target, size, |ui| match part {
            Part::Main => overlay.main_ui(ui),
            Part::Toast => overlay.toast_ui(ui),
        })?;

        if let Some(timer) = view.timer.take() {
            self.events.remove(timer);
        }
        match shown.again {
            Some(Duration::ZERO) => view.stale = true,
            Some(delay) => {
                let due = move |_: Instant, _: &mut (), shell: &mut Shell| {
                    let view = shell.view(part);
                    (view.stale, view.timer) = (true, None);
                    TimeoutAction::Drop
                };
                view.timer = self.events.insert_source(Timer::from_duration(delay), due).ok();
            }
            None => {}
        }
        if let Some(text) = shown.copied {
            crate::overlay::clipboard::copy(text);
        }
        if part == Part::Main && shown.cursor != self.cursor {
            self.cursor = shown.cursor;
            self.show_cursor();
        }
        if let Some(asked) = self.asked_at.take() {
            crate::overlay::log_timing("first frame", asked);
        }
        Ok(())
    }

    fn show_cursor(&self) {
        let icon = match self.cursor {
            egui::CursorIcon::PointingHand => CursorIcon::Pointer,
            egui::CursorIcon::Text => CursorIcon::Text,
            egui::CursorIcon::Crosshair => CursorIcon::Crosshair,
            egui::CursorIcon::Grab => CursorIcon::Grab,
            egui::CursorIcon::Grabbing => CursorIcon::Grabbing,
            egui::CursorIcon::ResizeHorizontal => CursorIcon::EwResize,
            egui::CursorIcon::ResizeVertical => CursorIcon::NsResize,
            egui::CursorIcon::ResizeNwSe => CursorIcon::NwseResize,
            egui::CursorIcon::ResizeNeSw => CursorIcon::NeswResize,
            egui::CursorIcon::Move => CursorIcon::Move,
            _ => CursorIcon::Default,
        };
        if let Some(pointer) = &self.pointer {
            // Fails when the pointer is not over us, and then it does not matter.
            let _ = pointer.set_cursor(&self.connection, icon);
        }
    }

    fn typed(&mut self, event: &KeyEvent, pressed: bool, repeat: bool) {
        let key = keys::from_symbol(event.keysym.raw());
        keys::deliver(&mut self.main.canvas, key, event.utf8.as_deref(), pressed, repeat);
    }
}

impl CompositorHandler for Shell {
    fn scale_factor_changed(&mut self, _: &Connection, _: &QueueHandle<Self>, surface: &wl_surface::WlSurface, scale: i32) {
        if let Some(part) = self.part_of(surface) {
            let view = self.view(part);
            view.stale = true;
            if let Some(window) = &mut view.window {
                window.scale = scale.max(1);
            }
        }
    }

    fn transform_changed(&mut self, _: &Connection, _: &QueueHandle<Self>, _: &wl_surface::WlSurface, _: wl_output::Transform) {}

    fn frame(&mut self, _: &Connection, _: &QueueHandle<Self>, surface: &wl_surface::WlSurface, _: u32) {
        if let Some(part) = self.part_of(surface)
            && let Some(window) = &mut self.view(part).window
        {
            window.waiting = false;
        }
    }

    fn surface_enter(&mut self, _: &Connection, _: &QueueHandle<Self>, surface: &wl_surface::WlSurface, output: &wl_output::WlOutput) {
        if self.part_of(surface) == Some(Part::Main)
            && let Some(info) = self.outputs.info(output)
        {
            // The portal counts in the compositor's units, as points do.
            self.overlay.set_desktop(info.logical_position.unwrap_or(info.location), 1.0);
        }
    }

    fn surface_leave(&mut self, _: &Connection, _: &QueueHandle<Self>, _: &wl_surface::WlSurface, _: &wl_output::WlOutput) {}
}

impl LayerShellHandler for Shell {
    /// The screen it was on is gone.
    fn closed(&mut self, _: &Connection, _: &QueueHandle<Self>, layer: &LayerSurface) {
        if let Some(part) = self.part_of(layer.wl_surface()) {
            self.close(part);
            if part == Part::Main {
                self.overlay.hide();
            }
        }
    }

    fn configure(&mut self, _: &Connection, _: &QueueHandle<Self>, layer: &LayerSurface, configure: LayerSurfaceConfigure, _: u32) {
        if let Some(part) = self.part_of(layer.wl_surface()) {
            let view = self.view(part);
            view.stale = true;
            if let Some(window) = &mut view.window {
                let (width, height) = configure.new_size;
                window.size = Some((width.max(1), height.max(1)));
            }
        }
    }
}

impl SeatHandler for Shell {
    fn seat_state(&mut self) -> &mut SeatState {
        &mut self.seats
    }

    fn new_seat(&mut self, _: &Connection, _: &QueueHandle<Self>, _: wl_seat::WlSeat) {}

    fn new_capability(&mut self, _: &Connection, queue: &QueueHandle<Self>, seat: wl_seat::WlSeat, capability: Capability) {
        match capability {
            Capability::Keyboard if self.keyboard.is_none() => {
                let repeated = Box::new(|shell: &mut Shell, _: &wl_keyboard::WlKeyboard, event: KeyEvent| shell.typed(&event, true, true));
                self.keyboard = self.seats.get_keyboard_with_repeat(queue, &seat, None, self.events.clone(), repeated).ok();
            }
            Capability::Pointer if self.pointer.is_none() => {
                let surface = self.compositor.create_surface(queue);
                let theme = ThemeSpec::default();
                self.pointer = self.seats.get_pointer_with_theme::<_, ()>(queue, &seat, self.shm.wl_shm(), surface, theme).ok();
            }
            _ => {}
        }
    }

    fn remove_capability(&mut self, _: &Connection, _: &QueueHandle<Self>, _: wl_seat::WlSeat, capability: Capability) {
        match capability {
            Capability::Keyboard => {
                if let Some(keyboard) = self.keyboard.take() {
                    keyboard.release();
                }
            }
            Capability::Pointer => self.pointer = None,
            _ => {}
        }
    }

    fn remove_seat(&mut self, _: &Connection, _: &QueueHandle<Self>, _: wl_seat::WlSeat) {}
}

impl KeyboardHandler for Shell {
    fn enter(
        &mut self,
        _: &Connection,
        _: &QueueHandle<Self>,
        _: &wl_keyboard::WlKeyboard,
        _: &wl_surface::WlSurface,
        _: u32,
        _: &[u32],
        _: &[Keysym],
    ) {
    }

    fn leave(&mut self, _: &Connection, _: &QueueHandle<Self>, _: &wl_keyboard::WlKeyboard, _: &wl_surface::WlSurface, _: u32) {
        self.main.canvas.set_modifiers(false, false, false);
    }

    fn press_key(&mut self, _: &Connection, _: &QueueHandle<Self>, _: &wl_keyboard::WlKeyboard, _: u32, event: KeyEvent) {
        self.typed(&event, true, false);
    }

    fn repeat_key(&mut self, _: &Connection, _: &QueueHandle<Self>, _: &wl_keyboard::WlKeyboard, _: u32, event: KeyEvent) {
        self.typed(&event, true, true);
    }

    fn release_key(&mut self, _: &Connection, _: &QueueHandle<Self>, _: &wl_keyboard::WlKeyboard, _: u32, event: KeyEvent) {
        self.typed(&event, false, false);
    }

    fn update_modifiers(
        &mut self,
        _: &Connection,
        _: &QueueHandle<Self>,
        _: &wl_keyboard::WlKeyboard,
        _: u32,
        modifiers: Modifiers,
        _: RawModifiers,
        _: u32,
    ) {
        self.main.canvas.set_modifiers(modifiers.ctrl, modifiers.alt, modifiers.shift);
        self.overlay.set_super(modifiers.logo);
    }
}

impl PointerHandler for Shell {
    fn pointer_frame(&mut self, _: &Connection, _: &QueueHandle<Self>, _: &wl_pointer::WlPointer, events: &[PointerEvent]) {
        for event in events {
            if self.part_of(&event.surface) != Some(Part::Main) {
                continue;
            }
            let position = Pos2::new(event.position.0 as f32, event.position.1 as f32);
            let canvas = &mut self.main.canvas;
            match &event.kind {
                PointerEventKind::Enter { .. } => {
                    canvas.pointer_moved(position);
                    self.show_cursor();
                }
                PointerEventKind::Motion { .. } => canvas.pointer_moved(position),
                PointerEventKind::Leave { .. } => canvas.push(egui::Event::PointerGone),
                PointerEventKind::Press { button, .. } | PointerEventKind::Release { button, .. } => {
                    let pressed = matches!(event.kind, PointerEventKind::Press { .. });
                    if let Some(button) = mouse_button(*button) {
                        canvas.pointer_button(button, pressed);
                    }
                }
                PointerEventKind::Axis { horizontal, vertical, .. } => {
                    let steps = Vec2::new(horizontal.value120 as f32, vertical.value120 as f32) / 120.0;
                    let older = Vec2::new(horizontal.discrete as f32, vertical.discrete as f32);
                    let smooth = Vec2::new(horizontal.absolute as f32, vertical.absolute as f32);
                    let wheel = if steps != Vec2::ZERO { steps } else { older };
                    if wheel != Vec2::ZERO {
                        canvas.scrolled(egui::MouseWheelUnit::Line, -wheel);
                    } else if smooth != Vec2::ZERO {
                        canvas.scrolled(egui::MouseWheelUnit::Point, -smooth);
                    }
                }
            }
        }
    }
}

/// Linux button codes, from input-event-codes.h.
fn mouse_button(code: u32) -> Option<egui::PointerButton> {
    match code {
        0x110 => Some(egui::PointerButton::Primary),
        0x111 => Some(egui::PointerButton::Secondary),
        0x112 => Some(egui::PointerButton::Middle),
        0x113 => Some(egui::PointerButton::Extra1),
        0x114 => Some(egui::PointerButton::Extra2),
        _ => None,
    }
}

impl OutputHandler for Shell {
    fn output_state(&mut self) -> &mut OutputState {
        &mut self.outputs
    }

    fn new_output(&mut self, _: &Connection, _: &QueueHandle<Self>, _: wl_output::WlOutput) {}

    fn update_output(&mut self, _: &Connection, _: &QueueHandle<Self>, _: wl_output::WlOutput) {}

    fn output_destroyed(&mut self, _: &Connection, _: &QueueHandle<Self>, _: wl_output::WlOutput) {}
}

impl ShmHandler for Shell {
    fn shm_state(&mut self) -> &mut Shm {
        &mut self.shm
    }
}

impl ProvidesRegistryState for Shell {
    fn registry(&mut self) -> &mut RegistryState {
        &mut self.registry
    }

    registry_handlers![OutputState, SeatState];
}

delegate_registry!(Shell);
smithay_client_toolkit::delegate_dispatch2!(Shell);
