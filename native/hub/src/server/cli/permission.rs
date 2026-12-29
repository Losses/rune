use anyhow::Result;
use log::info;

use hub::server::{
    api::remove_trusted_device,
    utils::permission::{find_device, parse_status, print_permission_table, short_fingerprint},
};

use crate::PermissionAction;

use ::discovery::{client::CertValidator, config::get_config_dir, server::PermissionManager};

pub async fn handle_permission(action: PermissionAction) -> Result<()> {
    let config_path = get_config_dir()?;
    let pm = PermissionManager::new(config_path.clone())?;

    match action {
        PermissionAction::Ls => {
            let users = pm.list_users().await;
            print_permission_table(&users);
        }
        PermissionAction::Modify { device, status } => {
            let users = pm.list_users().await;
            let user = find_device(&users, &device)?;
            let status = parse_status(&status)?;
            pm.change_user_status(&user.fingerprint, status.clone())
                .await?;
            // The device chose its alias, so it is escaped before it is logged.
            info!(
                "Status of {:?} {} set to {status:?}",
                user.alias,
                short_fingerprint(&user.fingerprint)
            );
        }
        PermissionAction::Delete { device } => {
            let users = pm.list_users().await;
            let user = find_device(&users, &device)?;
            let validator = CertValidator::new(config_path).await?;
            remove_trusted_device(&pm, &validator, &user.fingerprint).await?;
            info!(
                "Deleted {:?} {}",
                user.alias,
                short_fingerprint(&user.fingerprint)
            );
        }
    }
    Ok(())
}
