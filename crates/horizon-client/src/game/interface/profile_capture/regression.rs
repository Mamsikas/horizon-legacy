//! Paired, whole-build DX9 captures. Neither renderer nor vertex processing changes mid-run.
use super::*;

pub(crate) const SCENES: [&str; 3] = ["server_standing", "single_standing", "server_walk"];

pub(crate) fn commands(mut tree: Dispatcher) -> Dispatcher {
    if tree.has_horizon_profiler() {
        let profiler = tree.find("profiler").unwrap();
        let start = tree.literal(profiler, "start");
        let client = tree.literal(start, "client");
        for scene in SCENES {
            let node = tree.literal(client, scene);
            tree.executes(node, horizon_client::command::PROFILER_COMMAND);
        }
    }
    tree
}

impl Game<'_> {
    pub(super) fn start_dx9_regression(&mut self, scene: &str) {
        if self.profile_busy() {
            return self.profiler_status();
        }
        let Some(vp) = self.renderer.as_ref().and_then(|r| r.dx9_vertex_processing()) else {
            return;
        };
        let options = StartOptions {
            seconds: (scene != "server_walk").then_some(300),
            samples: false,
            gpu: GpuSwitch::Off,
            ..StartOptions::default()
        };
        match self.start_profile(Some(ProfileSide::Client), &options, Trigger::Command) {
            Ok(_) => {
                let sha = option_env!("HORIZON_D3D9_BUILD_SHA").unwrap_or("unknown");
                let mark = format!("DX9 control scene={scene} vp={vp} sha={sha}");
                self.profile.perf.mark(self.profile.perf.now(), &mark);
                log::info!("{mark}");
                self.notify(lines::started(Some(ProfileSide::Client)));
                self.notify(lines::marked(scene));
            }
            Err(error) => self.notify(lines::error(&error.to_string())),
        }
    }
}
