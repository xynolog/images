//! The supervisor run as an image runs it, over a `sh -c` child that dies on
//! cue, and an endpoint started here that answers its probe or stops
//! answering.
//!
//! Each test of a rule `shared/supervise.sh` keeps runs against the script
//! and the binary at once (`on_both`), and fails if it fails on either: that
//! is the record that the binary carries the rule. Each test of what the
//! binary does where the script falls short runs against the binary alone
//! (`Program::Binary`): a probe it cannot ask is refused, a stop waits for
//! the service, a hang is a timed event in the log, the log keeps whole lines,
//! and a life ignores no signal.
//!
//! They run where `scripts/test-rust.sh` runs them, in `rust:<channel>-alpine`
//! as root: there `sh` and `wget` are busybox's, as the images' are, and
//! `/xynolog-state` can be made.

mod harness;

use std::fs;
use std::time::{Duration, Instant};

use harness::{
    Health, NOBODY, Program, Supervised, a_start, event, fallback_directory, fresh_name, lived,
    on_both, state_directory, text,
};
use jiff::Timestamp;
use xynolog::service_texts::service_telemetry_log_lines_supervisor_counted;

/// Whether `line` is the event that the life of `name` ended.
fn exited(name: &str) -> impl Fn(&str) -> bool {
    let said = format!("{name} exited code=");
    move |line| text(line).is_some_and(|text| text.starts_with(&said))
}

/// Whether `line` is the event `said`.
fn the_event(said: &str) -> impl Fn(&str) -> bool {
    move |line| text(line) == Some(said)
}

/// Whether `line` is a line of the service's that says `said`.
fn the_line(said: &str) -> impl Fn(&str) -> bool {
    move |line| line == said
}

#[test]
fn a_name_and_a_probe_are_required_and_so_is_a_command() {
    on_both(|program| {
        let name = fresh_name();
        let without = [
            (None, Some(NOBODY), "SUPERVISE_NAME"),
            (Some(""), Some(NOBODY), "SUPERVISE_NAME"),
            (Some(name.as_str()), None, "SUPERVISE_PROBE"),
            (Some(name.as_str()), Some(""), "SUPERVISE_PROBE"),
            (None, None, "SUPERVISE_NAME"),
        ];
        for (given_name, probe, missing) in without {
            let mut refused =
                Supervised::spawn(program, given_name, probe, &["sh", "-c", "exit 0"]);
            assert_eq!(
                refused.ended(),
                2,
                "without {missing}:\n{}",
                refused.printed()
            );
            let said = format!("{missing} is required");
            refused.when(|line| line.contains(&said), 1);
        }
        let mut refused = Supervised::spawn(program, Some(&name), Some(NOBODY), &[]);
        assert_eq!(
            refused.ended(),
            1,
            "with no command:\n{}",
            refused.printed()
        );
        refused.when(
            |line| line.contains("no command given — expected the image CMD as arguments"),
            1,
        );
    });
}

#[test]
fn a_probe_that_is_no_http_url_is_refused() {
    let name = fresh_name();
    for probe in [
        "https://localhost:4000/api/health",
        "localhost:4000/health",
        "http://:4000/health",
        "http://localhost:port/health",
    ] {
        let mut refused = Supervised::spawn(
            Program::Binary,
            Some(&name),
            Some(probe),
            &["sh", "-c", "exit 0"],
        );
        assert_eq!(refused.ended(), 2, "with {probe}:\n{}", refused.printed());
        let said = format!("SUPERVISE_PROBE is no http:// URL: {probe}");
        refused.when(|line| line.contains(&said), 1);
    }
}

#[test]
fn the_events_log_is_on_the_state_mount_and_every_life_is_told_where() {
    on_both(|program| {
        let name = fresh_name();
        let log = state_directory(&name).join("events.log");
        let supervised = Supervised::spawn(
            program,
            Some(&name),
            Some(NOBODY),
            &["sh", "-c", r#"echo "events=$SUPERVISE_EVENTS"; exit 3"#],
        );
        supervised.when(|line| line.starts_with("events="), 2);
        let told = format!("events={}", log.display());
        assert_eq!(
            supervised.said(|line| line.starts_with("events="))[..2],
            [told.clone(), told]
        );
        assert!(
            supervised
                .logged()
                .iter()
                .any(|line| a_start(line, &name, Some(0))),
            "{} holds no start",
            log.display()
        );
    });
}

#[test]
fn where_the_state_mount_cannot_hold_it_the_events_log_is_in_tmp() {
    on_both(|program| {
        let name = fresh_name();
        // A file where the directory would be: it cannot be made there, as it
        // cannot where nothing is mounted at /xynolog-state.
        fs::write(state_directory(&name), "not a directory").expect("the state mount is writable");
        let supervised = Supervised::spawn(
            program,
            Some(&name),
            Some(NOBODY),
            &["sh", "-c", r#"echo "events=$SUPERVISE_EVENTS"; exit 3"#],
        );
        supervised.when(|line| line.starts_with("events="), 1);
        let log = fallback_directory(&name).join("events.log");
        assert_eq!(
            supervised.said(|line| line.starts_with("events="))[0],
            format!("events={}", log.display())
        );
        assert!(log.is_file(), "{} was not written", log.display());
    });
}

#[test]
fn each_event_is_a_timed_line_printed_and_logged_and_each_life_starts_with_protocols_line() {
    on_both(|program| {
        let began = Timestamp::now();
        let mut supervised = Supervised::start(program, NOBODY, "echo a life; exit 3");
        let name = supervised.name().to_owned();
        supervised.when(exited(&name), 2);
        supervised.signal("TERM");
        assert_eq!(supervised.ended(), 0);
        supervised.when(
            |line| text(line).is_some_and(|text| text.starts_with("stopped by TERM")),
            1,
        );
        let ended = Timestamp::now();

        // Every event is printed, and appended to the log, in the order it came.
        let printed = supervised.said(|line| line.starts_with("[supervise "));
        assert_eq!(supervised.logged(), printed);
        for line in &printed {
            let (at, _) = event(line).unwrap_or_else(|| panic!("{line:?} is not a timed event"));
            let window = began.as_second() - 1..=ended.as_second() + 1;
            assert!(
                window.contains(&at.as_second()),
                "{line:?} is not timed now"
            );
        }

        // Each life starts with Protocol's line, which carries the refusals so
        // far, and the service runs after it.
        let lives: Vec<String> =
            supervised.said(|line| line == "a life" || a_start(line, &name, None));
        assert!(
            lives.len() >= 4,
            "two lives were not started:\n{}",
            supervised.printed()
        );
        for (count, pair) in lives.chunks(2).enumerate() {
            assert!(
                a_start(&pair[0], &name, Some(count)),
                "{:?} is not start {count}",
                pair[0]
            );
            if let Some(life) = pair.get(1) {
                assert_eq!(life, "a life");
            }
        }
    });
}

/// Lines of filler that fill an events log to just under its cap, 100 bytes
/// each: the first start line puts it over.
const FILLER_LINES: usize = 2621;

fn filler(number: usize) -> String {
    let line = format!("filler {number:06} ");
    format!("{line}{}", "x".repeat(99 - line.len()))
}

/// `name`'s events log on the state mount, filled to just under its cap.
fn filled(name: &str) -> std::path::PathBuf {
    let directory = state_directory(name);
    fs::create_dir_all(&directory).expect("the state mount is writable");
    let log = directory.join("events.log");
    let lines: String = (0..FILLER_LINES)
        .map(|number| filler(number) + "\n")
        .collect();
    fs::write(&log, lines).expect("the events log is writable");
    log
}

/// Runs `program` over a log filled to just under its cap, until its first
/// death, and stops it: what is left of the log.
fn trimmed(program: Program) -> (Supervised, String) {
    let name = fresh_name();
    let log = filled(&name);
    let mut supervised =
        Supervised::spawn(program, Some(&name), Some(NOBODY), &["sh", "-c", "exit 3"]);
    supervised.when(exited(&name), 1);
    supervised.signal("TERM");
    assert_eq!(supervised.ended(), 0);
    supervised.when(
        |line| text(line).is_some_and(|text| text.starts_with("stopped by TERM")),
        1,
    );
    let kept = fs::read_to_string(&log).expect("the events log is readable");
    (supervised, kept)
}

#[test]
fn a_log_past_its_cap_is_cut_to_its_newest_half() {
    on_both(|program| {
        let (supervised, kept) = trimmed(program);
        assert!(
            kept.len() <= 131_072 + 1024,
            "a log of {} bytes was left past its cap",
            kept.len()
        );
        assert!(!kept.contains(&filler(0)), "the oldest line was kept");
        assert!(
            kept.contains(&filler(FILLER_LINES - 1)),
            "the newest filler was cut"
        );
        assert!(
            kept.lines()
                .any(|line| a_start(line, supervised.name(), Some(0))),
            "the start that put it over its cap was cut"
        );
        assert!(
            kept.ends_with(" — not restarting\n"),
            "the stop was not the last line"
        );
    });
}

#[test]
fn a_log_past_its_cap_keeps_whole_lines() {
    let (_supervised, kept) = trimmed(Program::Binary);
    let first = kept.lines().next().expect("the log holds a line");
    assert!(
        (0..FILLER_LINES).any(|number| first == filler(number)),
        "the log starts with part of a line: {first:?}"
    );
    for line in kept.lines() {
        assert!(
            event(line).is_some() || (0..FILLER_LINES).any(|number| line == filler(number)),
            "the log holds part of a line: {line:?}"
        );
    }
}

#[test]
fn a_service_that_stops_answering_once_it_has_answered_is_killed_and_one_that_never_answered_is_not()
 {
    on_both(|program| {
        let answered_once = Health::answering_once();
        let never = Health::never_answering();
        let hung = Supervised::start(program, &answered_once.url, "exec sleep 1000");
        let unready = Supervised::start(program, &never.url, "exec sleep 1000");
        let killed = hung.when(exited(hung.name()), 1);
        let death = hung.said(exited(hung.name())).remove(0);
        assert!(
            text(&death)
                .is_some_and(|text| text.starts_with(&format!("{} exited code=143 ", hung.name()))),
            "the hung service did not die by the TERM it was sent: {death:?}"
        );
        // Armed by its first answer after ten seconds, then three failures ten seconds apart.
        assert!(
            (35..=55).contains(&lived(&death)),
            "it was killed {}s after it started",
            lived(&death)
        );
        assert!(
            answered_once.asked() >= 4,
            "it was asked {} times",
            answered_once.asked()
        );

        // Past when an armed probe would have killed it, the service that never answered still runs.
        while killed.elapsed() < Duration::from_secs(5) {
            std::thread::sleep(Duration::from_millis(100));
        }
        assert!(
            never.asked() >= 3,
            "the unanswered probe was asked {} times",
            never.asked()
        );
        assert_eq!(
            unready.said(exited(unready.name())),
            Vec::<String>::new(),
            "a service whose probe never answered was killed"
        );
    });
}

#[test]
fn the_kill_of_a_hung_service_is_a_timed_event_in_the_log() {
    let health = Health::answering_once();
    let hung = Supervised::start(
        Program::Binary,
        &health.url,
        r#"echo "pid=$$"; exec sleep 1000"#,
    );
    let name = hung.name().to_owned();
    hung.when(|line| line.starts_with("pid="), 1);
    let pid = hung.said(|line| line.starts_with("pid="))[0]["pid=".len()..].to_owned();
    hung.when(exited(&name), 1);
    let killing =
        format!("{name}'s health probe failed 3x after arming — killing hung child {pid}");
    let logged = hung.logged();
    let kill = logged
        .iter()
        .map(String::as_str)
        .position(the_event(&killing))
        .unwrap_or_else(|| panic!("the log holds no {killing:?}:\n{}", logged.join("\n")));
    let death = logged
        .iter()
        .map(String::as_str)
        .position(exited(&name))
        .expect("the log holds the death");
    assert!(kill < death, "the kill was logged after the death");
    assert_eq!(
        hung.said(the_event(&killing)).len(),
        1,
        "the kill was not printed"
    );
}

#[test]
fn five_deaths_within_ten_seconds_of_their_starts_are_given_up_on() {
    on_both(|program| {
        let mut supervised = Supervised::start(program, NOBODY, "exit 3");
        let name = supervised.name().to_owned();
        assert_eq!(supervised.ended(), 1);
        let gave_up =
            "gave up: 5 rapid failures — a deterministic refusal should be visible, not looped";
        supervised.when(the_event(gave_up), 1);

        let starts = supervised.printed_when(|line| a_start(line, &name, None));
        assert_eq!(starts.len(), 5);
        for (count, (_, line)) in starts.iter().enumerate() {
            assert!(
                a_start(line, &name, Some(count)),
                "{line:?} is not start {count}"
            );
        }
        // Two seconds pass between a refusal and the next start.
        for pair in starts.windows(2) {
            assert!(pair[1].0 - pair[0].0 >= Duration::from_millis(1500));
        }
        let deaths = supervised.said(exited(&name));
        assert_eq!(deaths.len(), 5);
        for death in &deaths {
            assert!(
                text(death)
                    .is_some_and(|text| text.starts_with(&format!("{name} exited code=3 after ")))
            );
            assert!(lived(death) < 10);
        }
        // A refusal to boot is no crash loop: it is not waited out, and it is not called one.
        assert_eq!(
            supervised.said(|line| line.contains("crash-looping")),
            Vec::<String>::new()
        );
    });
}

#[test]
fn a_death_within_a_minute_is_crash_looping_waits_longer_each_time_and_a_stop_in_the_wait_is_answered_at_once()
 {
    on_both(|program| {
        // Past the ten seconds that make a refusal to boot, and then killed as the kernel kills what outgrows its memory.
        let mut supervised = Supervised::start(program, NOBODY, "sleep 11; kill -9 $$");
        let name = supervised.name().to_owned();
        let crash_looping =
            |line: &str| text(line).is_some_and(|text| text.contains(" is crash-looping: "));
        let first = supervised.when(crash_looping, 1);
        let second = supervised.when(crash_looping, 2);

        let looping = supervised.said(crash_looping);
        for (deaths, wait, line) in [(1, 2, &looping[0]), (2, 4, &looping[1])] {
            let said = text(line).expect("a crash loop's line is an event");
            let rest = said
                .strip_prefix(&format!(
                    "{name} is crash-looping: killed by signal 9, which under a memory ceiling is almost always running out of memory "
                ))
                .and_then(|rest| {
                    rest.strip_suffix(&format!(
                        "s after it started; deaths in a row within 60s of a start: {deaths}; the next start is in {wait}s"
                    ))
                })
                .unwrap_or_else(|| panic!("{said:?} is not death {deaths} of a crash loop"));
            assert!(["11", "12"].contains(&rest), "{said:?} lived {rest}s");
        }

        // The first wait was two seconds: the second life began no sooner.
        let second_life = supervised.when(|line| a_start(line, &name, None), 2);
        assert!(second_life - first >= Duration::from_millis(1500));

        // A TERM in the wait after the second death is answered at once, not when the wait is over.
        let told = Instant::now();
        supervised.signal("TERM");
        assert_eq!(supervised.ended(), 0);
        assert!(told.elapsed() < Duration::from_secs(3));
        supervised.when(
            the_event("stopped by TERM between lives — not restarting"),
            1,
        );
        assert!(second < told);

        // The restart count counts the lives alone: no other line names the start of the service.
        let counted = service_telemetry_log_lines_supervisor_counted(&name);
        let named = supervised.said(|line| line.contains(&counted));
        assert!(
            named.iter().all(|line| a_start(line, &name, None)),
            "{named:?}"
        );
        assert_eq!(named.len(), 2);
    });
}

#[test]
fn an_interrupt_between_lives_is_a_stop_answered_at_once() {
    on_both(|program| {
        let mut supervised = Supervised::start(program, NOBODY, "exit 3");
        let name = supervised.name().to_owned();
        supervised.when(exited(&name), 1);
        let told = Instant::now();
        supervised.signal("INT");
        assert_eq!(supervised.ended(), 0);
        assert!(
            told.elapsed() < Duration::from_millis(1500),
            "it was answered after the pause of two seconds"
        );
        supervised.when(
            the_event("stopped by TERM between lives — not restarting"),
            1,
        );
        assert_eq!(supervised.said(|line| a_start(line, &name, None)).len(), 1);
    });
}

/// A service that says which signal stopped it.
const TELLS_ITS_STOP: &str = "trap 'echo got TERM; exit 0' TERM; trap 'echo got INT; exit 0' INT; echo ready; while :; do sleep 1 & wait $!; done";

#[test]
fn a_stop_during_a_life_reaches_the_service_as_term_and_never_as_int() {
    on_both(|program| {
        let mut supervised = Supervised::start(program, NOBODY, TELLS_ITS_STOP);
        supervised.when(the_line("ready"), 1);
        supervised.signal("INT");
        supervised.when(the_line("got TERM"), 1);
        assert_eq!(supervised.ended(), 0);
        supervised.when(
            |line| text(line).is_some_and(|text| text.starts_with("stopped by TERM (exit ")),
            1,
        );
        assert_eq!(supervised.said(the_line("got INT")), Vec::<String>::new());
    });
}

#[test]
fn a_stop_during_a_life_waits_for_the_service_and_says_how_it_ended() {
    let mut supervised = Supervised::start(
        Program::Binary,
        NOBODY,
        "trap 'sleep 3; echo done; exit 7' TERM; echo ready; while :; do sleep 1 & wait $!; done",
    );
    supervised.when(the_line("ready"), 1);
    let told = Instant::now();
    supervised.signal("TERM");
    assert_eq!(supervised.ended(), 0);
    assert!(
        told.elapsed() >= Duration::from_millis(2500),
        "it exited {:?} after the TERM, before the service had stopped",
        told.elapsed()
    );
    let stopped = "stopped by TERM (exit 7) — not restarting";
    let done = supervised.when(the_line("done"), 1);
    let said = supervised.when(the_event(stopped), 1);
    assert!(
        done <= said,
        "the stop was said before the service had stopped"
    );
    assert_eq!(
        supervised.logged().last().and_then(|line| text(line)),
        Some(stopped)
    );
}

#[test]
fn a_life_reads_nothing_and_takes_every_signal_at_its_default() {
    // The life is no shell, as an image's CMD is none: a shell sets signals of its own.
    let masks = |line: &str| line.starts_with("SigIgn:") || line.starts_with("SigBlk:");
    // Started with HUP and QUIT ignored, as a parent may start it.
    let measured = Supervised::spawn_ignoring(
        Program::Binary,
        "HUP QUIT",
        Some(&fresh_name()),
        Some(NOBODY),
        &["grep", "-E", "^Sig(Ign|Blk):", "/proc/self/status"],
    );
    measured.when(masks, 2);
    let own = fs::read_to_string(format!("/proc/{}/status", measured.pid()))
        .expect("the supervisor's status is readable");
    let own_ignored = own
        .lines()
        .find_map(|line| line.strip_prefix("SigIgn:"))
        .and_then(|mask| u64::from_str_radix(mask.trim(), 16).ok())
        .expect("the supervisor's status says what it ignores");
    assert_eq!(
        own_ignored & 0b101,
        0b101,
        "the supervisor was not started with HUP and QUIT ignored"
    );
    let inherited: Vec<Vec<String>> = measured.said(masks)[..2]
        .iter()
        .map(|line| line.split_whitespace().map(str::to_owned).collect())
        .collect();
    assert_eq!(
        inherited,
        [
            ["SigBlk:", "0000000000000000"],
            ["SigIgn:", "0000000000000000"]
        ]
    );

    let reading = Supervised::spawn(
        Program::Binary,
        Some(&fresh_name()),
        Some(NOBODY),
        &["readlink", "/proc/self/fd/0"],
    );
    reading.when(|line| event(line).is_none(), 1);
    assert_eq!(reading.said(|line| event(line).is_none())[0], "/dev/null");
}
