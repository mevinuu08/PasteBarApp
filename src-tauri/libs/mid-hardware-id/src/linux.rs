use crate::errors::MIDError;

/// The id that systemd or D-Bus gave this installation. Both files can be read by every user, so no
/// other program has to be started.
pub(crate) fn get_mid_result() -> Result<String, MIDError> {
    ["/etc/machine-id", "/var/lib/dbus/machine-id"]
        .iter()
        .filter_map(|path| std::fs::read_to_string(path).ok())
        .find_map(|text| machine_id(&text))
        .ok_or(MIDError::ResultMidError)
}

fn machine_id(text: &str) -> Option<String> {
    let id = text.trim().to_lowercase();
    (id.len() == 32 && id.chars().all(|c| c.is_ascii_hexdigit())).then_some(id)
}

#[cfg(test)]
mod tests {
    use super::machine_id;

    #[test]
    fn only_a_real_id_counts() {
        let id = "0123456789abcdef0123456789abcdef";
        assert_eq!(machine_id(&format!("{id}\n")).as_deref(), Some(id));
        assert_eq!(machine_id("uninitialized\n"), None);
        assert_eq!(machine_id(""), None);
    }
}
