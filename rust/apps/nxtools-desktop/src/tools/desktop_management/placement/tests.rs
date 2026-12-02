use super::*;

fn rect(left: i32, top: i32, right: i32, bottom: i32) -> DesktopRect {
    DesktopRect {
        left,
        top,
        right,
        bottom,
    }
}

fn display(name: &str, primary: bool, dpi: u32, work_area: DesktopRect) -> DesktopDisplay {
    DesktopDisplay {
        device_name: name.into(),
        is_primary: primary,
        dpi,
        bounds: work_area,
        work_area,
    }
}

fn basket(id: u128, device: &str, edge: DesktopEdge, anchor: f64) -> DesktopBasket {
    DesktopBasket {
        id: uuid::Uuid::from_u128(id),
        name: "工作".into(),
        directory: std::path::PathBuf::from(r"C:\Baskets\Work"),
        display_device_name: device.into(),
        edge,
        anchor,
        panel_width: 360.0,
        panel_height: 320.0,
        layout: Default::default(),
        order: Vec::new(),
        auto_collapse_on_outside_click: true,
        auto_collapse_on_open: true,
        panel_opacity: 94,
        item_origins: Default::default(),
    }
}

#[test]
fn missing_display_uses_non_origin_primary_without_mutating_saved_binding() {
    let saved = basket(1, "LEFT", DesktopEdge::Right, 0.25);
    let original = saved.clone();
    let displays = [
        display("OTHER", false, 96, rect(-1600, -900, 0, 0)),
        display("PRIMARY", true, 144, rect(400, 100, 2320, 1140)),
    ];
    let placements = compute_placements(std::slice::from_ref(&saved), &displays);
    assert_eq!(placements.len(), 1);
    let placed = &placements[0];
    assert_eq!(placed.device_name, "PRIMARY");
    assert!(placed.used_fallback);
    assert_eq!(placed.tab_rect, rect(2272, 332, 2320, 446));
    assert_eq!(saved, original);
}

fn contains(outer: DesktopRect, inner: DesktopRect) -> bool {
    inner.left >= outer.left
        && inner.top >= outer.top
        && inner.right <= outer.right
        && inner.bottom <= outer.bottom
}

fn environment(cursor: &str, displays: Vec<DesktopDisplay>) -> DesktopEnvironment {
    DesktopEnvironment {
        documents_directory: None,
        desktop_directory: r"C:\Desktop".into(),
        public_desktop_directory: None,
        cursor_device_name: cursor.into(),
        displays,
    }
}

const EDGES: [DesktopEdge; 4] = [
    DesktopEdge::Left,
    DesktopEdge::Right,
    DesktopEdge::Top,
    DesktopEdge::Bottom,
];

#[test]
fn reconnect_restores_preferred_device_anchor_and_dimensions() {
    let saved = basket(1, "LEFT", DesktopEdge::Bottom, 0.8);
    let original = saved.clone();
    let primary = display("PRIMARY", true, 96, rect(200, 400, 2120, 1440));
    let preferred = display("LEFT", false, 144, rect(-1920, -1080, 0, -40));
    let before = compute_placements(
        std::slice::from_ref(&saved),
        &[primary.clone(), preferred.clone()],
    );
    let missing = compute_placements(std::slice::from_ref(&saved), std::slice::from_ref(&primary));
    assert!(missing[0].used_fallback);
    let restored = compute_placements(std::slice::from_ref(&saved), &[preferred, primary]);
    assert_eq!(before, restored);
    assert!(!restored[0].used_fallback);
    assert_eq!(saved, original);
}

#[test]
fn every_edge_keeps_absolute_tab_inside_expanded_client_at_all_anchors_and_dpis() {
    for dpi in [96, 120, 144] {
        let screen = display("LEFT", true, dpi, rect(-1600, -1000, -200, -80));
        for edge in EDGES {
            for anchor in [0.0, 0.1, 0.5, 0.9, 1.0] {
                let saved = basket(1, "LEFT", edge, anchor);
                let placed = compute_placements(&[saved], std::slice::from_ref(&screen));
                let placed = &placed[0];
                assert!(contains(screen.work_area, placed.panel_rect));
                assert!(contains(placed.panel_rect, placed.tab_rect));
                assert_eq!(
                    placed.panel_rect.left + placed.tab_offset.x,
                    placed.tab_rect.left
                );
                assert_eq!(
                    placed.panel_rect.top + placed.tab_offset.y,
                    placed.tab_rect.top
                );
                if vertical(edge) {
                    assert_eq!(width(placed.tab_rect), 32 * dpi as i32 / 96);
                    assert_eq!(height(placed.tab_rect), 76 * dpi as i32 / 96);
                } else {
                    assert_eq!(width(placed.tab_rect), 88 * dpi as i32 / 96);
                    assert_eq!(height(placed.tab_rect), 32 * dpi as i32 / 96);
                }
                assert_eq!(width(placed.panel_rect), 360 * dpi as i32 / 96);
                assert_eq!(height(placed.panel_rect), 320 * dpi as i32 / 96);
                match edge {
                    DesktopEdge::Left => assert_eq!(placed.tab_rect.left, screen.work_area.left),
                    DesktopEdge::Right => assert_eq!(placed.tab_rect.right, screen.work_area.right),
                    DesktopEdge::Top => assert_eq!(placed.tab_rect.top, screen.work_area.top),
                    DesktopEdge::Bottom => {
                        assert_eq!(placed.tab_rect.bottom, screen.work_area.bottom)
                    }
                }
            }
        }
    }
}

#[test]
fn top_and_bottom_taskbars_are_excluded_not_scaled_or_offset_twice() {
    for work in [rect(0, 60, 1920, 1080), rect(0, 0, 1920, 1020)] {
        let mut screen = display("MAIN", true, 144, work);
        screen.bounds = rect(0, 0, 1920, 1080);
        for edge in EDGES {
            let placed = compute_placements(
                &[basket(1, "MAIN", edge, 1.0)],
                std::slice::from_ref(&screen),
            );
            assert!(contains(work, placed[0].panel_rect));
            if vertical(edge) {
                assert_eq!(width(placed[0].tab_rect), 48);
                assert_eq!(height(placed[0].tab_rect), 114);
            } else {
                assert_eq!(width(placed[0].tab_rect), 132);
                assert_eq!(height(placed[0].tab_rect), 48);
            }
        }
    }
}

#[test]
fn shared_seams_keep_both_collapsed_and_expanded_rectangles_on_their_own_display() {
    let displays = [
        display("LEFT", false, 144, rect(-1920, 0, 0, 1040)),
        display("RIGHT", true, 96, rect(0, 0, 1920, 1040)),
    ];
    let saved = [
        basket(1, "LEFT", DesktopEdge::Right, 0.5),
        basket(2, "RIGHT", DesktopEdge::Left, 0.5),
    ];
    let placed = compute_placements(&saved, &displays);
    assert_eq!(placed[0].tab_rect.right, 0);
    assert_eq!(placed[0].panel_rect.right, 0);
    assert_eq!(placed[1].tab_rect.left, 0);
    assert_eq!(placed[1].panel_rect.left, 0);
    assert_eq!(width(placed[0].panel_rect), 540);
    assert_eq!(width(placed[1].panel_rect), 360);
}

#[test]
fn edge_tab_extents_are_slim_readable_bounded_and_name_dependent() {
    let screen = display("MAIN", true, 120, rect(0, 0, 1920, 1040));
    for (name, expected_width) in [
        ("A", 110),
        ("abcdefghijklmnop", 180),
        ("收纳筐".repeat(30).as_str(), 225),
    ] {
        let mut saved = basket(1, "MAIN", DesktopEdge::Top, 0.5);
        saved.name = name.into();
        let placed = compute_placements(&[saved], std::slice::from_ref(&screen));
        assert_eq!(width(placed[0].tab_rect), expected_width);
        assert_eq!(height(placed[0].tab_rect), 40);
    }
    for (name, expected_height) in [
        ("A", 95),
        ("12345", 135),
        ("收纳筐".repeat(30).as_str(), 210),
    ] {
        let mut saved = basket(1, "MAIN", DesktopEdge::Right, 0.5);
        saved.name = name.into();
        let placed = compute_placements(&[saved], std::slice::from_ref(&screen));
        assert_eq!(width(placed[0].tab_rect), 40);
        assert_eq!(height(placed[0].tab_rect), expected_height);
    }
}

#[test]
fn same_edge_collisions_use_nearest_slot_with_stable_id_priority() {
    let screen = display("MAIN", true, 96, rect(0, 0, 1000, 1000));
    for edge in EDGES {
        let saved = [
            basket(1, "MAIN", edge, 0.5),
            basket(2, "MAIN", edge, 0.5),
            basket(3, "MAIN", edge, 0.5),
        ];
        let placed = compute_placements(&saved, std::slice::from_ref(&screen));
        let (center, extent) = edge_axis(placed[0].tab_rect, edge);
        assert_eq!(edge_axis(placed[1].tab_rect, edge).0, center - extent - 4);
        assert_eq!(edge_axis(placed[2].tab_rect, edge).0, center + extent + 4);
        assert!(placed.iter().all(|placed| !placed.edge_exhausted));
        let reordered = compute_placements(
            &[saved[2].clone(), saved[0].clone(), saved[1].clone()],
            std::slice::from_ref(&screen),
        );
        assert_eq!(placed[0], reordered[1]);
        assert_eq!(placed[1], reordered[2]);
        assert_eq!(placed[2], reordered[0]);
    }
}

#[test]
fn occupied_slots_on_other_edges_or_devices_do_not_displace_user_intent() {
    let displays = [
        display("A", true, 96, rect(0, 0, 1000, 1000)),
        display("B", false, 96, rect(1000, 0, 2000, 1000)),
    ];
    let saved = [
        basket(1, "A", DesktopEdge::Left, 0.23),
        basket(2, "A", DesktopEdge::Right, 0.23),
        basket(3, "B", DesktopEdge::Left, 0.23),
    ];
    let placed = compute_placements(&saved, &displays);
    assert_eq!(placed[0].tab_rect.top, 213);
    assert!(
        placed
            .iter()
            .all(|placed| placed.tab_rect.top == 213 && !placed.edge_exhausted)
    );
}

#[test]
fn exhausted_edge_returns_every_basket_at_its_reachable_requested_anchor() {
    let screen = display("MAIN", true, 96, rect(-100, 50, 100, 150));
    let saved: Vec<_> = (1..=5)
        .map(|id| basket(id, "MAIN", DesktopEdge::Right, 0.5))
        .collect();
    let placed = compute_placements(&saved, std::slice::from_ref(&screen));
    assert_eq!(placed.len(), saved.len());
    assert!(!placed[0].edge_exhausted);
    for placed in &placed[1..] {
        assert!(placed.edge_exhausted);
        assert_eq!(placed.tab_rect.top, 62);
        assert!(contains(screen.work_area, placed.tab_rect));
    }
}

#[test]
fn tiny_work_area_clamps_tab_and_panel_without_losing_local_offset() {
    let screen = display("TINY", true, 144, rect(-40, -30, -10, -10));
    for edge in EDGES {
        let placed = compute_placements(
            &[basket(1, "TINY", edge, 1.0)],
            std::slice::from_ref(&screen),
        );
        assert_eq!(placed[0].tab_rect, screen.work_area);
        assert_eq!(placed[0].panel_rect, screen.work_area);
        assert_eq!(placed[0].tab_offset, TabOffset { x: 0, y: 0 });
        let snapped = snap_placement(
            &basket(1, "TINY", edge, 1.0),
            placed[0].tab_rect,
            std::slice::from_ref(&screen),
        )
        .expect("tiny snap");
        assert_eq!(snapped.anchor, 0.5);
    }
}

#[test]
fn initial_position_uses_cursor_display_right_edge_and_nearest_free_center() {
    let env = environment(
        "LEFT",
        vec![
            display("MAIN", true, 96, rect(0, 0, 1920, 1040)),
            display("LEFT", false, 144, rect(-1920, -100, 0, 940)),
        ],
    );
    let center = initial_placement("工作", &[], &env).expect("initial");
    assert_eq!(center.display_device_name, "LEFT");
    assert_eq!(center.edge, DesktopEdge::Right);
    assert_eq!(center.anchor, 0.5);
    let existing = basket(1, "LEFT", DesktopEdge::Right, 0.5);
    let free =
        initial_placement("工作", std::slice::from_ref(&existing), &env).expect("free initial");
    let created = basket(2, &free.display_device_name, free.edge, free.anchor);
    let placed = compute_placements(&[existing, created], &env.displays);
    assert_eq!(placed[0].tab_rect.top - placed[1].tab_rect.top, 120);
    assert!(!placed[1].edge_exhausted);
}

#[test]
fn snap_roundtrips_every_edge_without_native_pixel_rescaling() {
    let displays = [display("MAIN", true, 144, rect(-1920, -1080, 0, -40))];
    for edge in EDGES {
        for anchor in [0.1, 0.5, 0.9] {
            let saved = basket(1, "MAIN", edge, anchor);
            let placed = compute_placements(std::slice::from_ref(&saved), &displays);
            let snapped = snap_placement(&saved, placed[0].tab_rect, &displays).expect("snap");
            assert_eq!(snapped.edge, edge);
            assert!((snapped.anchor - anchor).abs() < 0.001);
            let mut updated = saved.clone();
            updated.anchor = snapped.anchor;
            assert_eq!(
                compute_placements(&[updated], &displays)[0].tab_rect,
                placed[0].tab_rect
            );
        }
    }
}

#[test]
fn snap_selects_each_surrounding_display_and_its_work_area_edge() {
    let displays = [
        display("MAIN", true, 96, rect(200, 200, 1200, 1200)),
        display("LEFT", false, 120, rect(-800, 200, 200, 1200)),
        display("ABOVE", false, 144, rect(200, -800, 1200, 200)),
        display("RIGHT", false, 144, rect(1200, 200, 2200, 1200)),
        display("BELOW", false, 120, rect(200, 1200, 1200, 2200)),
    ];
    let saved = basket(1, "MAIN", DesktopEdge::Right, 0.5);
    for (native, device, edge) in [
        (rect(-790, 600, -678, 632), "LEFT", DesktopEdge::Left),
        (rect(600, -790, 712, -758), "ABOVE", DesktopEdge::Top),
        (rect(2080, 600, 2192, 632), "RIGHT", DesktopEdge::Right),
        (rect(600, 2158, 712, 2190), "BELOW", DesktopEdge::Bottom),
    ] {
        let snapped = snap_placement(&saved, native, &displays).expect("new display snap");
        assert_eq!(snapped.display_device_name, device);
        assert_eq!(snapped.edge, edge);
        assert!((0.0..=1.0).contains(&snapped.anchor));
    }
}

#[test]
fn snap_shared_seam_tie_prefers_primary_and_outside_rect_uses_nearest_display() {
    let displays = [
        display("LEFT", false, 96, rect(-1000, 0, 0, 1000)),
        display("MAIN", true, 96, rect(0, 0, 1000, 1000)),
    ];
    let saved = basket(1, "LEFT", DesktopEdge::Right, 0.5);
    let snapped = snap_placement(&saved, rect(-56, 400, 56, 432), &displays).expect("seam snap");
    assert_eq!(snapped.display_device_name, "MAIN");
    assert_eq!(snapped.edge, DesktopEdge::Left);
    let outside =
        snap_placement(&saved, rect(-1500, 400, -1388, 432), &displays).expect("outside snap");
    assert_eq!(outside.display_device_name, "LEFT");
    assert_eq!(outside.edge, DesktopEdge::Left);
}

#[test]
fn unavailable_environment_has_no_geometry_or_saved_placement() {
    let saved = basket(1, "MISSING", DesktopEdge::Top, 0.5);
    assert!(compute_placements(std::slice::from_ref(&saved), &[]).is_empty());
    assert!(initial_placement("new", &[], &environment("", vec![])).is_none());
    assert!(snap_placement(&saved, rect(0, 0, 112, 32), &[]).is_none());
    assert!(snap_placement(&saved, rect(0, 0, 0, 0), &[]).is_none());
}

#[test]
fn stale_cursor_and_case_insensitive_device_binding_resolve_without_mutation() {
    let env = environment(
        "MISSING",
        vec![display("MAIN", true, 96, rect(300, 500, 1300, 1500))],
    );
    assert_eq!(
        initial_placement("new", &[], &env)
            .expect("primary initial")
            .display_device_name,
        "MAIN"
    );
    let placed = compute_placements(&[basket(1, "main", DesktopEdge::Right, 0.5)], &env.displays);
    assert_eq!(placed[0].device_name, "MAIN");
    assert!(!placed[0].used_fallback);
}

#[test]
fn panel_is_at_least_as_large_as_tab_even_if_requested_extent_is_smaller() {
    let mut saved = basket(1, "MAIN", DesktopEdge::Bottom, 0.5);
    saved.panel_width = 20.0;
    saved.panel_height = 10.0;
    let placed = compute_placements(
        &[saved],
        &[display("MAIN", true, 96, rect(0, 0, 1000, 1000))],
    );
    assert_eq!(placed[0].panel_rect, placed[0].tab_rect);
}

#[test]
fn collision_search_matches_exhaustive_nearest_free_slots() {
    let occupied = [(17, 26), (34, 46), (72, 83)];
    for extent in [5_i32, 9, 20, 90] {
        for desired in 10..=100 - extent {
            let expected = (10..=100 - extent)
                .filter(|&start| {
                    occupied
                        .iter()
                        .all(|&(a, b)| start + extent + 3 <= a || start >= b + 3)
                })
                .min_by_key(|&start| ((start - desired).abs(), start));
            let actual = nearest_free(desired, 10, 90, extent, 3, &occupied);
            assert_eq!(
                actual,
                expected.map_or((desired, true), |start| (start, false))
            );
        }
    }
}
