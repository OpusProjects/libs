// The process's own resource use, under the standard Prometheus names
// (process_resident_memory_bytes, process_cpu_seconds_total, ...) so stock
// dashboards and alerts work unchanged.
//
// Read from /proc at scrape time rather than through a collector crate: the
// files are a few hundred bytes, the reads are cheap enough for a blocking
// call on a scrape, and it adds nothing to the dependency tree. Linux only:
// that is where this runs (containers), and elsewhere the series are simply
// absent rather than wrong.
#[cfg(target_os = "linux")]
pub(crate) fn record_process_gauges() {
    let read = |file: &str| std::fs::read_to_string(format!("/proc/self/{file}")).ok();

    let stats = read("status")
        .map(|text| parse_proc_status(&text))
        .unwrap_or_default();
    set(
        "process_resident_memory_bytes",
        stats.resident_bytes.map(|n| n as f64),
    );
    set(
        "process_virtual_memory_bytes",
        stats.virtual_bytes.map(|n| n as f64),
    );
    set("process_threads", stats.threads.map(|n| n as f64));

    // A gauge under a counter's name: the exporter's counters are integers,
    // and CPU time in whole seconds would make rate() useless at the scale of
    // a quiet service. rate() works the same on either type.
    let cpu = read("stat").and_then(|text| parse_stat_cpu_seconds(&text));
    set("process_cpu_seconds_total", cpu);

    // Less the one read_dir itself holds open while it lists the directory.
    let open = std::fs::read_dir("/proc/self/fd").ok();
    let open = open.map(|entries| entries.count().saturating_sub(1) as f64);
    set("process_open_fds", open);
    let max = read("limits").and_then(|text| parse_max_open_files(&text));
    set("process_max_fds", max.map(|n| n as f64));
}

// A number that could not be read leaves its series as it was: absent if it
// was never read, rather than a zero that would be wrong.
fn set(name: &'static str, value: Option<f64>) {
    if let Some(value) = value {
        metrics::gauge!(name).set(value);
    }
}

#[cfg(not(target_os = "linux"))]
pub(crate) fn record_process_gauges() {}

#[derive(Debug, Default, PartialEq)]
struct ProcStatus {
    resident_bytes: Option<u64>,
    virtual_bytes: Option<u64>,
    threads: Option<u64>,
}

// `/proc/self/status` reports memory in kB ("VmRSS:   123456 kB"), which
// sidesteps the page size that /proc/self/statm would need.
fn parse_proc_status(text: &str) -> ProcStatus {
    let mut stats = ProcStatus::default();
    for line in text.lines() {
        let Some((key, rest)) = line.split_once(':') else {
            continue;
        };
        let number = rest
            .split_whitespace()
            .next()
            .and_then(|n| n.parse::<u64>().ok());
        match key {
            "VmRSS" => stats.resident_bytes = number.map(|kb| kb * 1024),
            "VmSize" => stats.virtual_bytes = number.map(|kb| kb * 1024),
            "Threads" => stats.threads = number,
            _ => {}
        }
    }
    stats
}

// User plus system CPU time of the whole process, every thread, from
// `/proc/self/stat` (fields 14 and 15). Not /proc/self/schedstat: that file
// is per TASK, so it counts only the main thread, while the work runs on the
// runtime's worker threads, and the rate read close to zero under load.
//
// The values are in clock ticks of USER_HZ, which Linux fixes at 100 for
// everything it reports under /proc regardless of the kernel's own tick rate.
// The process name (field 2) is in parentheses and may itself contain spaces
// or parentheses, so the fields are counted from after the LAST ')'.
const USER_HZ: f64 = 100.0;

fn parse_stat_cpu_seconds(text: &str) -> Option<f64> {
    let after_name = &text[text.rfind(')')? + 1..];
    // Field 3 (state) is the first after the name: utime is field 14 and
    // stime field 15, so 11 and 12 here.
    let mut fields = after_name.split_whitespace().skip(11);
    let utime: u64 = fields.next()?.parse().ok()?;
    let stime: u64 = fields.next()?.parse().ok()?;
    Some((utime + stime) as f64 / USER_HZ)
}

// The soft limit from the "Max open files" row of /proc/self/limits.
// "unlimited" has no number to report, so the series is left out.
fn parse_max_open_files(text: &str) -> Option<u64> {
    let row = text
        .lines()
        .find(|line| line.starts_with("Max open files"))?;
    row.trim_start_matches("Max open files")
        .split_whitespace()
        .next()?
        .parse()
        .ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn status_memory_is_reported_in_bytes() {
        let status = "Name:\tmy-service\nVmSize:\t  2048 kB\nVmRSS:\t   512 kB\nThreads:\t17\n";
        assert_eq!(
            parse_proc_status(status),
            ProcStatus {
                resident_bytes: Some(512 * 1024),
                virtual_bytes: Some(2048 * 1024),
                threads: Some(17),
            }
        );
    }

    #[test]
    fn a_status_without_numbers_has_nothing_to_report() {
        let status = "a line of another kind\nVmRSS:\nVmSize:\t? kB\n";
        assert_eq!(parse_proc_status(status), ProcStatus::default());
    }

    #[test]
    fn a_number_that_could_not_be_read_is_left_out() {
        crate::install();
        set("example_unread", None);
        assert!(!crate::render().contains("example_unread"));
        set("example_read", Some(1.5));
        assert!(crate::render().contains("example_read 1.5"));
    }

    #[test]
    fn stat_cpu_time_is_user_plus_system_in_seconds() {
        // A name with spaces and a ')' of its own must not shift the fields.
        let line = "4242 (tokio rt) worker)) S 1 4242 4242 0 -1 4194560 100 0 0 0 \
                    250 150 0 0 20 0 9 0 12345 0 0";
        assert_eq!(parse_stat_cpu_seconds(line), Some(4.0));
        assert_eq!(parse_stat_cpu_seconds(""), None);
        assert_eq!(parse_stat_cpu_seconds("1 (x) S"), None);
    }

    #[test]
    fn max_open_files_takes_the_soft_limit() {
        let limits = "Limit                     Soft Limit           Hard Limit           Units\n\
                      Max open files            1024                 524288               files\n";
        assert_eq!(parse_max_open_files(limits), Some(1024));
        let unlimited =
            "Max open files            unlimited            unlimited            files\n";
        assert_eq!(parse_max_open_files(unlimited), None);
        assert_eq!(parse_max_open_files("Max open files\n"), None);
        assert_eq!(parse_max_open_files(""), None);
    }

    // On the platform this ships on, the real files parse into real numbers.
    #[cfg(target_os = "linux")]
    #[test]
    fn this_process_reports_its_own_memory() {
        let status = std::fs::read_to_string("/proc/self/status").unwrap();
        assert!(parse_proc_status(&status).resident_bytes.unwrap() > 0);
        let stat = std::fs::read_to_string("/proc/self/stat").unwrap();
        assert!(parse_stat_cpu_seconds(&stat).is_some());
    }
}
