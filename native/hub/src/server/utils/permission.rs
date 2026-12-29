use anyhow::{Context, Result};
use colored::*;

use discovery::server::{UserStatus, UserSummary};

pub fn print_permission_table(users: &[UserSummary]) {
    for (i, user) in users.iter().enumerate() {
        let index = i + 1;
        let index_str = format!("[{index}]").red().bold();
        let alias = user.alias.cyan().bold();
        let device_info = format!("{} ({})", user.device_model, user.device_type).blue();
        let fingerprint = short_fingerprint(&user.fingerprint).magenta();
        let status = match user.status {
            UserStatus::Approved => "Approved".green(),
            UserStatus::Pending => "Pending".yellow(),
            UserStatus::Blocked => "Blocked".red(),
        };

        println!("{index_str} {alias} {device_info} {fingerprint} {status}");
    }
}

/// The part of a fingerprint that `permission ls` shows.
pub fn short_fingerprint(fingerprint: &str) -> String {
    fingerprint.chars().take(8).collect()
}

/// Finds a listed device by its number in the list, or by the start of its
/// fingerprint, which stays the same when other devices come and go.
pub fn find_device<'a>(users: &'a [UserSummary], device: &str) -> Result<&'a UserSummary> {
    // Fingerprints are written in runes, so a number is always a list position.
    if let Ok(index) = device.parse::<usize>() {
        return index
            .checked_sub(1)
            .and_then(|i| users.get(i))
            .with_context(|| format!("Invalid index: {index} (valid range: 1-{})", users.len()));
    }
    let mut matches = users
        .iter()
        .filter(|user| !device.is_empty() && user.fingerprint.starts_with(device));
    match (matches.next(), matches.next()) {
        (Some(user), None) => Ok(user),
        (Some(_), Some(_)) => {
            anyhow::bail!("Several devices have a fingerprint starting with {device}")
        }
        (None, _) => anyhow::bail!("No device has a fingerprint starting with {device:?}"),
    }
}

pub fn parse_status(input: &str) -> Result<UserStatus> {
    match input.to_lowercase().as_str() {
        "approved" => Ok(UserStatus::Approved),
        "pending" => Ok(UserStatus::Pending),
        "blocked" => Ok(UserStatus::Blocked),
        _ => anyhow::bail!("Invalid status: {}", input),
    }
}

#[cfg(test)]
mod tests {
    use std::time::SystemTime;

    use discovery::{
        server::{UserStatus, UserSummary},
        utils::DeviceType,
    };

    use super::find_device;

    fn device(fingerprint: &str) -> UserSummary {
        UserSummary {
            alias: "device".into(),
            fingerprint: fingerprint.into(),
            device_model: "model".into(),
            device_type: DeviceType::Desktop,
            status: UserStatus::Pending,
            add_time: SystemTime::UNIX_EPOCH,
        }
    }

    #[test]
    fn a_device_is_found_by_number_or_by_an_unambiguous_fingerprint() {
        let users = [device("ᚠᚡᚣ"), device("ᚠᚢᚣ")];
        assert_eq!(find_device(&users, "2").unwrap().fingerprint, "ᚠᚢᚣ");
        // The start of a fingerprint names the same device after an earlier one is gone.
        assert_eq!(find_device(&users[1..], "ᚠᚢ").unwrap().fingerprint, "ᚠᚢᚣ");
        for wrong in ["0", "3", "ᚠ", "ᚣ", ""] {
            assert!(find_device(&users, wrong).is_err(), "{wrong:?}");
        }
    }
}
