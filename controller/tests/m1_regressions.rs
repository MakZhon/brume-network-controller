use brume_controller::{
    domain::{EngineState, Observation, QueueState, Reading},
    engines::EngineInspector,
    platform::{CommandRunner, Input, Inspector, PlatformInspector, Scenario},
};

struct Sample<'a> {
    ps: Option<&'a str>,
    table: Option<&'a str>,
}

impl CommandRunner for Sample<'_> {
    fn read(&self, input: Input) -> Reading<&str> {
        match (input, self.ps, self.table) {
            (Input::Ps, Some(ps), _) => Ok(ps),
            (Input::IptablesSave, _, Some(table)) => Ok(table),
            (other, _, _) => Scenario::Running.read(other),
        }
    }
}

fn ps_snapshot(command: &str) -> String {
    format!("PID USER VSZ STAT COMMAND\n1 root 1400 S /sbin/procd\n1824 nobody 2000 S {command}\n")
}

fn inspect_ps(ps: &str) -> brume_controller::domain::Engine {
    Inspector(Sample {
        ps: Some(ps),
        table: None,
    })
    .nfqws2()
}

#[test]
fn relative_brume_command_is_running() {
    let ps = ps_snapshot("./nfq2/nfqws2 @/opt/zapret2/youtube-working.args --test-only");
    let engine = inspect_ps(&ps);
    assert_eq!(engine.state, EngineState::Running);
    let Observation::Known { value } = engine.processes else {
        panic!("missing processes")
    };
    assert_eq!(value.len(), 1);
    assert_eq!(value[0].pid, 1824);
    assert!(!value[0].argv.iter().any(|a| a.contains("--test-only")));
}

#[test]
fn absolute_brume_command_is_running() {
    let ps = ps_snapshot("/opt/zapret2/nfq2/nfqws2 @/opt/zapret2/youtube-working.args");
    assert_eq!(inspect_ps(&ps).state, EngineState::Running);
}

#[test]
fn executable_name_has_to_match() {
    for command in ["nfqws2-helper", "/bin/grep nfqws2", "sh ./nfq2/nfqws2"] {
        assert_eq!(
            inspect_ps(&ps_snapshot(command)).state,
            EngineState::Stopped
        );
    }
}

#[test]
fn mixed_paths_count_both_processes() {
    let ps = ps_snapshot("./nfq2/nfqws2") + "1825 nobody 2100 R nfqws2\n";
    assert_eq!(inspect_ps(&ps).state, EngineState::Multiple);
}

fn table_state(rule: &str) -> QueueState {
    let table = format!("*mangle\n:FORWARD ACCEPT [0:0]\n[1:20] -A FORWARD {rule}\nCOMMIT\n");
    Inspector(Sample {
        ps: None,
        table: Some(&table),
    })
    .firewall()
    .state
}

#[test]
fn comment_cannot_invent_queue() {
    let rule = r#"-p tcp -m comment --comment "old -j NFQUEUE --queue-num 200 example" -j ACCEPT"#;
    assert_eq!(table_state(rule), QueueState::Absent);
}

#[test]
fn comment_cannot_hide_queue() {
    let rule = r#"-p udp -m comment --comment "old -j ACCEPT example" -j NFQUEUE --queue-num 200"#;
    assert_eq!(table_state(rule), QueueState::Present);
}

#[test]
fn comments_handle_escapes_and_invalid_quotes() {
    let escaped = r#"-p tcp -m comment --comment "a \" -j ACCEPT b" -j NFQUEUE --queue-num 200"#;
    let broken = r#"-p tcp -m comment --comment "oops -j NFQUEUE --queue-num 200"#;
    let simple = "-p tcp -m comment --comment label -j NFQUEUE --queue-num 200";
    assert_eq!(table_state(escaped), QueueState::Present);
    assert_eq!(table_state(broken), QueueState::Unknown);
    assert_eq!(table_state(simple), QueueState::Present);
}

#[test]
fn unquoted_rule_still_works() {
    let rule = "-i br-lan -o eth1 -p tcp -m tcp --dport 443 -m connbytes --connbytes 0:19 --connbytes-mode packets --connbytes-dir original -j NFQUEUE --queue-num 200 --queue-bypass";
    assert_eq!(table_state(rule), QueueState::Present);
}
