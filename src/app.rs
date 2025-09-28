use std::sync::Arc;

use hecs::World;
use winit::{
    application::ApplicationHandler, event::WindowEvent, event_loop::ActiveEventLoop,
    window::Window,
};

#[cfg(target_arch = "wasm32")]
use std::cell::RefCell;
#[cfg(target_arch = "wasm32")]
use std::rc::Rc;

use crate::{game::Game, render::ForwardRenderer};

pub struct App<G: Game> {
    pub window: Option<Arc<Window>>,
    pub world: World,
    pub renderer: Option<ForwardRenderer>,
    pub game: G,
    #[cfg(target_arch = "wasm32")]
    pub renderer_slot: Option<Rc<RefCell<Option<ForwardRenderer>>>>,
}
impl<G: Game> ApplicationHandler for App<G> {
    fn resumed(&mut self, event_loop: &ActiveEventLoop) {
        if self.window.is_none() {
            #[cfg(not(target_arch = "wasm32"))]
            let window_attributes =
                winit::window::WindowAttributes::default().with_title("My Game");

            #[cfg(target_arch = "wasm32")]
            let window_attributes = {
                use wasm_bindgen::JsCast;
                use web_sys::HtmlCanvasElement;
                use winit::platform::web::WindowAttributesExtWebSys;

                let canvas = web_sys::window()
                    .unwrap()
                    .document()
                    .unwrap()
                    .get_element_by_id("my-canvas")
                    .unwrap()
                    .dyn_into::<HtmlCanvasElement>()
                    .unwrap();

                winit::window::WindowAttributes::default()
                    .with_title("My Game")
                    .with_canvas(Some(canvas))
            };

            let window = Arc::new(event_loop.create_window(window_attributes).unwrap());

            #[cfg(not(target_arch = "wasm32"))]
            {
                let renderer = pollster::block_on(ForwardRenderer::new(&window))
                    .expect("Failed to create renderer");
                self.renderer = Some(renderer);
                self.game
                    .update(&mut self.world, self.renderer.as_mut().unwrap());
                if let Some(renderer) = self.renderer.as_mut() {
                    self.game.setup(&mut self.world, renderer);
                }
            }

            #[cfg(target_arch = "wasm32")]
            {
                use std::cell::RefCell;
                use std::rc::Rc;
                use wasm_bindgen_futures::spawn_local;

                let slot: Rc<RefCell<Option<ForwardRenderer>>> = Rc::new(RefCell::new(None));
                self.renderer_slot = Some(slot.clone());

                let window_clone = window.clone();

                spawn_local(async move {
                    let renderer = ForwardRenderer::new(&window_clone)
                        .await
                        .expect("Failed to create renderer (wasm)");
                    *slot.borrow_mut() = Some(renderer);
                });
            }

            self.window = Some(window);
        }
    }

    fn window_event(
        &mut self,
        event_loop: &ActiveEventLoop,
        _window_id: winit::window::WindowId,
        event: WindowEvent,
    ) {
        match event {
            WindowEvent::CloseRequested => event_loop.exit(),
            WindowEvent::RedrawRequested => {
                let Some(window) = self.window.as_ref() else {
                    return;
                };

                if _window_id != window.id() {
                    return;
                }
                if let Some(renderer) = self.renderer.as_mut() {
                    self.game.update(&mut self.world, renderer);
                } else {
                    #[cfg(target_arch = "wasm32")]
                    self.check_wasm_renderer_ready();
                }
            }
            WindowEvent::Resized(size) => {
                if let Some(renderer) = self.renderer.as_mut() {
                    renderer.resize(size.width, size.height);
                }
            }
            _ => {}
        }
    }

    fn about_to_wait(&mut self, _event_loop: &ActiveEventLoop) {
        if let Some(window) = &self.window {
            window.request_redraw();
        }
    }

    fn new_events(&mut self, _: &ActiveEventLoop, _: winit::event::StartCause) {}
}

#[cfg(target_arch = "wasm32")]
impl<G: Game> App<G> {
    pub fn check_wasm_renderer_ready(&mut self) {
        let mut renderer_is_ready = false;
        if let Some(slot_rc) = self.renderer_slot.as_ref() {
            if slot_rc.borrow().is_some() {
                renderer_is_ready = true;
            }
        }

        if renderer_is_ready {
            if let Some(slot_rc) = self.renderer_slot.take() {
                if let Some(renderer) = slot_rc.borrow_mut().take() {
                    self.renderer = Some(renderer);

                    if let Some(r) = self.renderer.as_mut() {
                        self.game.setup(&mut self.world, r);
                    }
                }
            }
        }
    }
}
