//! Released GPUI external-offer capability probes; no user files or native drag are started.
use gpui_kit::prelude::*;
use gpui_kit::{
    AnyWindowHandle, Context, DragMoveEvent, ExternalPaths, FileDropEvent, Render, TestAppContext,
    VisualTestContext, Window, div, point, px, size,
};
use std::cell::{Cell, RefCell};
use std::path::PathBuf;
use std::rc::Rc;

struct OfferProbe {
    moves: Rc<Cell<usize>>,
    drops: Rc<RefCell<Vec<Vec<PathBuf>>>>,
}

impl Render for OfferProbe {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        let moves = self.moves.clone();
        let drops = self.drops.clone();
        div()
            .id("desktop-management-offer-probe")
            .size_full()
            .on_drag_move(move |_: &DragMoveEvent<ExternalPaths>, _, _| {
                moves.set(moves.get() + 1);
            })
            .on_drop(move |paths: &ExternalPaths, window, cx| {
                let paths = paths.paths().to_vec();
                let drops = drops.clone();
                window.defer(cx, move |_, _| drops.borrow_mut().push(paths));
            })
    }
}

fn surface(
    cx: &mut TestAppContext,
    moves: Rc<Cell<usize>>,
    drops: Rc<RefCell<Vec<Vec<PathBuf>>>>,
) -> AnyWindowHandle {
    let (_, surface) = cx.add_window_view(move |window, cx| {
        let probe = cx.new(|_| OfferProbe { moves, drops });
        gpui_kit::base::Root::new(probe, window, cx)
    });
    surface.update(|window, _| window.window_handle())
}

fn offer() -> ExternalPaths {
    ExternalPaths(
        [
            PathBuf::from(r"C:\Desktop\office.lnk"),
            PathBuf::from(r"C:\Desktop\folder"),
        ]
        .into_iter()
        .collect(),
    )
}

#[gpui_kit::test]
fn desktop_management_external_offer_survives_panel_resize_once(cx: &mut TestAppContext) {
    cx.update(gpui_kit::init);
    let moves = Rc::new(Cell::new(0));
    let drops = Rc::new(RefCell::new(Vec::new()));
    let handle = surface(cx, moves.clone(), drops.clone());
    let mut window = VisualTestContext::from_window(handle, cx);
    window.simulate_resize(size(px(112.0), px(32.0)));
    window.simulate_event(FileDropEvent::Entered {
        position: point(px(20.0), px(16.0)),
        paths: offer(),
    });
    assert!(moves.get() > 0, "tab receives the external drag-over");
    window.simulate_resize(size(px(360.0), px(280.0)));
    window.simulate_event(FileDropEvent::Pending {
        position: point(px(180.0), px(120.0)),
    });
    window.simulate_event(FileDropEvent::Submit {
        position: point(px(180.0), px(120.0)),
    });
    window.run_until_parked();
    assert_eq!(drops.borrow().as_slice(), &[offer().paths().to_vec()]);
    window.simulate_event(FileDropEvent::Exited);
    window.simulate_event(FileDropEvent::Ended);
    window.run_until_parked();
    assert_eq!(drops.borrow().len(), 1);
}

#[gpui_kit::test]
fn desktop_management_external_offer_reenters_another_window(cx: &mut TestAppContext) {
    cx.update(gpui_kit::init);
    let first_moves = Rc::new(Cell::new(0));
    let first_drops = Rc::new(RefCell::new(Vec::new()));
    let first_handle = surface(cx, first_moves.clone(), first_drops.clone());
    let second_moves = Rc::new(Cell::new(0));
    let second_drops = Rc::new(RefCell::new(Vec::new()));
    let second_handle = surface(cx, second_moves.clone(), second_drops.clone());
    let mut first = VisualTestContext::from_window(first_handle, cx);
    let mut second = VisualTestContext::from_window(second_handle, cx);
    first.simulate_resize(size(px(112.0), px(32.0)));
    first.simulate_event(FileDropEvent::Entered {
        position: point(px(20.0), px(16.0)),
        paths: offer(),
    });
    first.simulate_event(FileDropEvent::Exited);
    second.simulate_scale_factor_change(1.5);
    second.simulate_resize(size(px(360.0), px(280.0)));
    second.simulate_event(FileDropEvent::Entered {
        position: point(px(30.0), px(30.0)),
        paths: offer(),
    });
    second.simulate_event(FileDropEvent::Submit {
        position: point(px(30.0), px(30.0)),
    });
    second.run_until_parked();
    assert!(first_moves.get() > 0);
    assert!(second_moves.get() > 0);
    assert!(first_drops.borrow().is_empty());
    assert_eq!(
        second_drops.borrow().as_slice(),
        &[offer().paths().to_vec()]
    );
}
