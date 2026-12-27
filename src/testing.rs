//! Fixtures shared by tests.

use crate::{
    apps::{Group, Kind},
    sampler::{Mem, Proc, ProcId, Snapshot},
};
use std::sync::Arc;

pub fn proc(pid: i32, name: &str, group: &str) -> Proc {
    Proc {
        id: ProcId { pid, start: pid as u64 * 100 },
        ppid: 1,
        name: name.into(),
        cmd: format!("/usr/bin/{name}").into(),
        user: "ada".into(),
        state: 'S',
        cpu: 0.,
        cpu_ms: 0,
        mem: 1 << 20,
        working_set: 1 << 21,
        peak: 1 << 22,
        delta: 0,
        commit: 1 << 23,
        faults: 0,
        threads: 1,
        nice: 0,
        realtime: false,
        disk: Some(0.),
        net: None,
        net_bytes: None,
        io: Some(Default::default()),
        handles: Some(4),
        session: None,
        gpu: 0.,
        gpu_engine: None,
        gpu_card: None,
        gpu_mem: Some(0),
        power: 0.,
        power_trend: 0.,
        own: true,
        elevated: false,
        kernel: false,
        arch: Some("x64"),
        exe: None,
        service: None,
        package: None,
        description: None,
        app_package: None,
        group: Arc::new(Group {
            kind: Kind::App,
            key: group.into(),
            title: group.into(),
            icon: None,
            entry: None,
            cgroup: None,
            critical: false,
        }),
    }
}

pub fn snapshot(procs: Vec<Proc>) -> Snapshot {
    Snapshot {
        procs,
        mem: Mem { total: 1 << 30, available: 1 << 29, ..Default::default() },
        ..Default::default()
    }
}
