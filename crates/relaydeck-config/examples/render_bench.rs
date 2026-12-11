use std::time::Instant;

use relaydeck_config::{RenderInputs, render_mihomo_config};
use relaydeck_protocol::{AppConfig, Profile};

fn main() {
    let target = 10 * 1024 * 1024;
    let mut base = String::with_capacity(target + 128);
    base.push_str("mixed-port: 7890\nproxies: []\nrules:\n- MATCH,DIRECT\n");
    while base.len() < target {
        base.push_str("# relaydeck render baseline padding\n");
    }
    base.truncate(target);
    let inputs = RenderInputs {
        app: AppConfig::default(),
        profile: Profile::local("render-bench", "render-bench.yaml"),
        base_yaml: base,
        merge_yaml: String::new(),
        script: String::new(),
    };
    let started = Instant::now();
    match render_mihomo_config(&inputs) {
        Ok(rendered) => println!(
            "render_10mib_ms={} input_bytes={} output_bytes={} warnings={}",
            started.elapsed().as_secs_f64() * 1000.0,
            inputs.base_yaml.len(),
            rendered.yaml.len(),
            rendered.warnings.len()
        ),
        Err(error) => {
            eprintln!("render benchmark failed: {error}");
            std::process::exit(1);
        }
    }
}
