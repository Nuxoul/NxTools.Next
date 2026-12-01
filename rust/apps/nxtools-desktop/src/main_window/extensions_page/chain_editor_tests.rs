use super::{HandlerReference, RouteCommand, change_route, move_reference};

fn reference(package: &str, handler: &str) -> HandlerReference {
    HandlerReference {
        package_id: package.into(),
        handler_id: handler.into(),
    }
}

#[test]
fn insertion_moves_exact_package_and_handler_references_in_both_directions() {
    let first = reference("package.first", "resolve");
    let second = reference("package.second", "resolve");
    let third = reference("package.first", "other-resolver");
    let mut route = vec![first.clone(), second.clone(), third.clone()];
    assert!(move_reference(&mut route, &first, 3));
    assert_eq!(route, [second.clone(), third.clone(), first.clone()]);
    assert!(move_reference(&mut route, &first, 0));
    assert_eq!(route, [first, second, third]);
}

#[test]
fn adjacent_and_invalid_insertion_targets_leave_the_route_unchanged() {
    let original = vec![reference("one", "resolve"), reference("two", "resolve")];
    for (item, boundary) in [
        (original[0].clone(), 0),
        (original[0].clone(), 1),
        (original[1].clone(), 1),
        (original[1].clone(), 2),
        (original[0].clone(), 3),
        (reference("missing", "resolve"), 1),
    ] {
        let mut route = original.clone();
        assert!(!move_reference(&mut route, &item, boundary));
        assert_eq!(route, original);
    }
}

#[test]
fn buttons_and_menu_commands_share_exact_reference_reordering() {
    let first = reference("package", "first");
    let second = reference("package", "second");
    let third = reference("package", "third");
    let mut route = vec![first.clone(), second.clone(), third.clone()];
    assert!(change_route(&mut route, &second, RouteCommand::Up));
    assert_eq!(route, [second.clone(), first.clone(), third.clone()]);
    assert!(change_route(&mut route, &second, RouteCommand::Down));
    assert_eq!(route, [first.clone(), second.clone(), third.clone()]);
    assert!(!change_route(&mut route, &first, RouteCommand::Up));
    assert!(!change_route(&mut route, &third, RouteCommand::Down));
    assert_eq!(route, [first, second, third]);
}

#[test]
fn removal_uses_the_reference_not_a_previously_rendered_row_index() {
    let first = reference("package", "first");
    let second = reference("package", "second");
    let third = reference("package", "third");
    let mut route = vec![first.clone(), second.clone(), third.clone()];
    assert!(move_reference(&mut route, &second, 3));
    assert!(change_route(&mut route, &second, RouteCommand::Remove));
    assert_eq!(route, [first.clone(), third.clone()]);
    assert!(!change_route(&mut route, &second, RouteCommand::Remove));
    assert_eq!(route, [first, third]);
}

#[test]
fn full_eight_stage_routes_reorder_without_duplication_or_lost_metadata() {
    let original: Vec<_> = (0..8)
        .map(|index| reference(&format!("package.{index}"), "resolver"))
        .collect();
    let mut route = original.clone();
    for item in &original {
        move_reference(&mut route, item, 0);
    }
    assert_eq!(route, original.iter().rev().cloned().collect::<Vec<_>>());
    assert_eq!(route.len(), 8);
    for item in &original {
        assert_eq!(route.iter().filter(|actual| *actual == item).count(), 1);
    }
}
