#![cfg(test)]

use puptr_core::config::{Config, LlmConnection};
use puptr_core::credentials::is_local;

#[test]
fn ipv6_loopback_is_a_local_server() {
    assert!(is_local("http://[::1]:11434/v1"));
}

#[test]
fn url_userinfo_cannot_turn_a_remote_host_into_local() {
    // Строка до ':' здесь — имя пользователя, не имя сервера.
    assert!(!is_local("https://localhost:password@remote.invalid/v1"));
    assert!(!is_local("https://127.0.0.1:password@remote.invalid/v1"));
    assert!(!is_local("https://localhost.attacker.invalid/v1"));
}

#[test]
fn independent_fields_of_the_same_connection_survive_merged_save() {
    let path = std::path::Path::new(env!("AUDIT_ARTIFACTS")).join("merge.toml");
    let mut base = Config::default();
    base.engine.llm.active = "test".into();
    base.engine.llm.connections.insert(
        "test".into(),
        LlmConnection {
            label: "Original label".into(),
            model: "original-model".into(),
            base_url: "http://localhost:11434/v1".into(),
            ..Default::default()
        },
    );
    base.save_to(&path).unwrap();

    let mut window_a = base.clone();
    let mut window_b = base.clone();
    window_a.engine.llm.active_connection_mut().unwrap().model = "new-model".into();
    window_b.engine.llm.active_connection_mut().unwrap().label = "New label".into();

    window_b.save_merged_to(&base, &path).unwrap();
    window_a.save_merged_to(&base, &path).unwrap();

    let saved = Config::load_from(&path).unwrap();
    let connection = saved.engine.llm.active_connection().unwrap();
    assert_eq!(connection.model, "new-model");
    assert_eq!(
        connection.label, "New label",
        "правка модели не должна отменять переименование из другого окна"
    );
}
