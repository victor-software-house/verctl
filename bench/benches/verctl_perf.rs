//! Callgrind instruction and cache benchmarks for `verctl`.

use std::hint::black_box;

use gungraun::{library_benchmark, library_benchmark_group, main};
use verctl_bench::{
    parse_config, parse_fragments, render_changelog_batch, setup_changelog_inputs,
    setup_config_toml, setup_fragments,
};
use verctl_core::changelog::{Dependency, ReleaseInput};

fn drop_str(result: (String, usize)) {
    drop(black_box(result));
}

fn drop_vec(result: (Vec<String>, usize)) {
    drop(black_box(result));
}

fn drop_changelog(result: ((Vec<ReleaseInput>, Vec<Dependency>), usize)) {
    drop(black_box(result));
}

#[library_benchmark(setup = setup_config_toml, teardown = drop_str)]
fn config_parse_and_validate(body: String) -> (String, usize) {
    let count = black_box(parse_config(black_box(&body)));
    (body, count)
}

#[library_benchmark(setup = setup_fragments, teardown = drop_vec)]
fn fragment_parse_batch(raw: Vec<String>) -> (Vec<String>, usize) {
    let count = black_box(parse_fragments(black_box(&raw)));
    (raw, count)
}

#[library_benchmark(setup = setup_changelog_inputs, teardown = drop_changelog)]
fn changelog_render_batch(
    inputs: (Vec<ReleaseInput>, Vec<Dependency>),
) -> ((Vec<ReleaseInput>, Vec<Dependency>), usize) {
    let bytes = black_box(render_changelog_batch(black_box(&inputs)));
    (inputs, bytes)
}

library_benchmark_group!(
    name = verctl_core_group,
    benchmarks = [
        config_parse_and_validate,
        fragment_parse_batch,
        changelog_render_batch
    ]
);

main!(library_benchmark_groups = verctl_core_group);
