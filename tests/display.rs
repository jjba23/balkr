// balkr -- a bar surface for GTK4 Wayland shells
//
// SPDX-License-Identifier: MIT
// Copyright © Josep Bigorra <jjbigorra@gmail.com>

//! A plugged-in screen, a rotated panel and a rescaled display all reach the bar
//! as a stream of signals.  These are the decisions it makes once that stream
//! has settled: whether anything has to happen, and whether the windows have to
//! be built again or only sized again.

use balkr::display::{Change, Output, classify, describe};

fn output(connector: &str, width: i32, height: i32, scale: i32) -> Output {
    Output::new(connector, width, height, scale)
}

fn laptop() -> Output {
    output("eDP-1", 1920, 1200, 1)
}

fn external() -> Output {
    output("DP-1", 2560, 1440, 1)
}

#[test]
fn the_same_outputs_at_the_same_extent_need_no_answer() {
    assert_eq!(
        classify(&[laptop(), external()], &[laptop(), external()]),
        Change::Same
    );
}

#[test]
fn a_plugged_in_or_unplugged_screen_is_a_layout_change() {
    assert_eq!(
        classify(&[laptop()], &[laptop(), external()]),
        Change::Layout
    );
    assert_eq!(
        classify(&[laptop(), external()], &[laptop()]),
        Change::Layout
    );
    // The first announcement after a start with no outputs known.
    assert_eq!(classify(&[], &[laptop()]), Change::Layout);
    // Every screen gone.
    assert_eq!(classify(&[laptop()], &[]), Change::Layout);
}

#[test]
fn the_same_screens_in_another_order_are_a_layout_change() {
    // A monitor rule is resolved to an index in this list, so the order decides
    // which screen a bar lands on.
    assert_eq!(
        classify(&[laptop(), external()], &[external(), laptop()]),
        Change::Layout
    );
}

#[test]
fn a_connector_that_changed_its_name_is_a_layout_change() {
    // The compositor re-announced the port under another name: a bar pinned to
    // the old name must stop finding it.
    assert_eq!(
        classify(
            &[output("DP-1", 2560, 1440, 1)],
            &[output("DP-2", 2560, 1440, 1)]
        ),
        Change::Layout
    );
}

#[test]
fn a_resized_or_rescaled_screen_only_needs_its_size_applied_again() {
    assert_eq!(
        classify(&[laptop()], &[output("eDP-1", 2560, 1600, 1)]),
        Change::Geometry
    );
    assert_eq!(
        classify(&[laptop()], &[output("eDP-1", 1920, 1200, 2)]),
        Change::Geometry
    );
    // A rotation swaps the two extents of the same screen.
    assert_eq!(
        classify(&[laptop()], &[output("eDP-1", 1200, 1920, 1)]),
        Change::Geometry
    );
}

#[test]
fn one_screen_resized_among_two_is_still_a_geometry_change() {
    assert_eq!(
        classify(
            &[laptop(), external()],
            &[laptop(), output("DP-1", 3840, 2160, 2)]
        ),
        Change::Geometry
    );
}

#[test]
fn an_output_that_reports_no_scale_is_read_as_one() {
    // An output that is being torn down reports a zero scale; reading that as
    // a rescale would repaint every bar on the way out.
    assert_eq!(output("eDP-1", 1920, 1200, 0).scale, 1);
    assert_eq!(
        classify(&[laptop()], &[output("eDP-1", 1920, 1200, 0)]),
        Change::Same
    );
}

#[test]
fn a_description_names_every_output_or_none() {
    assert_eq!(describe(&[]), "none");
    assert_eq!(
        describe(&[laptop(), external()]),
        "eDP-1 1920x1200@1, DP-1 2560x1440@1"
    );
}
