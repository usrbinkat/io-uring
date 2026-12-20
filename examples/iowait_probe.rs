//! Parks one thread in `submit_and_wait(1)` with a receive on a quiet
//! socket in flight for the given number of seconds, then prints the I/O
//! pressure its own cgroup accrued meanwhile (`io.pressure` `some`
//! `total`, microseconds). Run it in a cgroup of its own
//! (`systemd-run --user --scope`) to see what one ring waiter costs:
//!
//! `iowait_probe on|off <seconds>`: `on` sets the ring up with
//! `IoUring::set_no_iowait`.

use std::io::Write;
use std::os::unix::io::AsRawFd;
use std::os::unix::net::UnixStream;
use std::time::Duration;

use io_uring::{opcode, types, IoUring};

fn io_some_total() -> u64 {
    let cgroup = std::fs::read_to_string("/proc/self/cgroup").expect("/proc/self/cgroup");
    let path = cgroup
        .lines()
        .find_map(|line| line.strip_prefix("0::"))
        .expect("a cgroup v2 path");
    let pressure = std::fs::read_to_string(format!("/sys/fs/cgroup{path}/io.pressure"))
        .expect("the cgroup's io.pressure");
    pressure
        .lines()
        .find_map(|line| line.strip_prefix("some "))
        .and_then(|fields| fields.split(' ').find_map(|f| f.strip_prefix("total=")))
        .expect("some total")
        .parse()
        .expect("a count")
}

fn main() {
    let mut args = std::env::args().skip(1);
    let no_iowait = match args.next().as_deref() {
        Some("on") => true,
        Some("off") => false,
        _ => panic!("usage: iowait_probe on|off <seconds>"),
    };
    let seconds: u64 = args.next().and_then(|s| s.parse().ok()).expect("seconds");

    let (ours, peer) = UnixStream::pair().expect("socket pair");
    let waiter = std::thread::spawn(move || {
        let mut ring = IoUring::new(4).expect("ring");
        let applied = no_iowait && ring.set_no_iowait();
        eprintln!(
            "no_iowait requested={no_iowait} applied={applied} feature={}",
            ring.params().is_feature_no_iowait()
        );
        let mut buf = [0u8; 1];
        let recv = opcode::Recv::new(types::Fd(ours.as_raw_fd()), buf.as_mut_ptr(), 1).build();
        // SAFETY: `buf` and `ours` outlive the receive: the thread waits
        // for its completion before either is dropped.
        unsafe { ring.submission().push(&recv) }.expect("queue has room");
        ring.submit_and_wait(1).expect("the receive completes");
    });
    std::thread::sleep(Duration::from_millis(200));
    let before = io_some_total();
    std::thread::sleep(Duration::from_secs(seconds));
    let after = io_some_total();
    (&peer).write_all(b"x").expect("wake the receive");
    waiter.join().expect("waiter");
    println!(
        "io_some_total_delta_us={} over {}s",
        after - before,
        seconds
    );
}
