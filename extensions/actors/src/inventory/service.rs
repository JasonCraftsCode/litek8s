//! The dispatch credential can read stock and reservation outcomes. Closing
//! IDs and exporting inventory history require a separate recovery identity.

use super::{Cursor, Inventory, Order};
use crate::api::{self, Caller};
use anyhow::{Context, Result, ensure};
use http::StatusCode;
use serde::Deserialize;
use serde_json::{Value, json};
use std::path::{Path, PathBuf};

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Settings {
    tls_config: PathBuf,
    database: PathBuf,
    tenant: String,
    connector: String,
    reconciler: Option<String>,
    generation: i64,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct List {
    cursor: Cursor,
}

struct Service {
    settings: Settings,
    inventory: Inventory,
}

fn error(status: StatusCode, reason: &str) -> (u16, Value) {
    (status.as_u16(), api::error(status, reason).1)
}

impl Service {
    fn open(settings: Settings) -> Result<Self> {
        ensure!(
            !settings.connector.is_empty()
                && settings
                    .reconciler
                    .as_ref()
                    .is_none_or(|v| !v.is_empty() && v != &settings.connector),
            "inventory dispatch and recovery require distinct identities"
        );
        let inventory = Inventory::open(&settings.database)?;
        inventory.fence(
            &settings.tenant,
            &format!("inventory/{}", settings.tenant),
            settings.generation,
        )?;
        Ok(Self {
            settings,
            inventory,
        })
    }

    fn handle(
        &self,
        caller: Caller,
        method: &str,
        path: &str,
        body: Value,
    ) -> Result<(u16, Value)> {
        let settings = &self.settings;
        let dispatch = caller.subject == settings.connector;
        let recovery = Some(&caller.subject) == settings.reconciler.as_ref();
        let denied = || Ok(error(StatusCode::FORBIDDEN, "inventory_denied"));
        if method != "POST"
            || caller.role != "connector"
            || caller.tenant != settings.tenant
            || !(dispatch || recovery)
        {
            return denied();
        }
        match path {
            "/v1alpha1/inventory/snapshot" if recovery && body == json!({}) => {
                let cursor = self
                    .inventory
                    .snapshot(&caller.tenant, &format!("inventory/{}", caller.tenant))?;
                if cursor.generation != settings.generation {
                    return denied();
                }
                Ok((200, serde_json::to_value(cursor)?))
            }
            "/v1alpha1/inventory/list" if recovery => {
                let List { cursor } = serde_json::from_value(body)?;
                if cursor.tenant != caller.tenant || cursor.generation != settings.generation {
                    return denied();
                }
                Ok((
                    200,
                    serde_json::to_value(self.inventory.list(&cursor, 32)?)?,
                ))
            }
            _ => {
                // The transaction also compares the persisted fence. An old
                // process cannot accept a caller who supplies the new number.
                if body["tenant"] != caller.tenant || body["generation"] != settings.generation {
                    return denied();
                }
                if Order::parse(&body).is_err() {
                    return Ok(error(StatusCode::CONFLICT, "inventory_precondition"));
                }
                let response = match path {
                    "/v1alpha1/inventory/stock" if dispatch => self.inventory.stock(&body),
                    "/v1alpha1/inventory/deliver" if dispatch => self.inventory.deliver(&body),
                    "/v1alpha1/inventory/close" if recovery => self.inventory.close(&body),
                    "/v1alpha1/inventory/lookup" => match self.inventory.lookup(&body) {
                        Ok(Some(receipt)) => Ok(receipt),
                        Ok(None) => return Ok(error(StatusCode::NOT_FOUND, "outcome_unknown")),
                        Err(err) => Err(err),
                    },
                    _ => return denied(),
                };
                match response {
                    Ok(receipt) => Ok((200, receipt)),
                    Err(err) if err.is::<rusqlite::Error>() => Err(err),
                    Err(_) => Ok(error(StatusCode::CONFLICT, "inventory_conflict")),
                }
            }
        }
    }
}

pub async fn run(config: &Path) -> Result<()> {
    let mut settings: Settings =
        serde_json::from_slice(&std::fs::read(config).context("read inventory settings")?)
            .context("invalid inventory settings")?;
    let base = config
        .parent()
        .context("expected inventory configuration file")?;
    let tls = base.join(&settings.tls_config);
    settings.database = base.join(settings.database);
    let service = Service::open(settings)?;
    api::serve(&tls, move |caller, method, path, body| {
        service.handle(caller, method, path, body)
    })
    .await
}

#[cfg(test)]
mod tests {
    use super::*;

    fn client(subject: &str) -> Caller {
        Caller {
            tenant: "shop-8".into(),
            subject: subject.into(),
            role: "connector".into(),
            fresh: false,
        }
    }

    fn service(path: &Path, generation: i64) -> Result<Service> {
        Service::open(Settings {
            tls_config: "test".into(),
            database: path.into(),
            tenant: "shop-8".into(),
            connector: format!("dispatch-{generation}"),
            reconciler: Some(format!("reconcile-{generation}")),
            generation,
        })
    }

    #[test]
    fn dispatch_cannot_close_or_export_and_reconciliation_cannot_write() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let svc = service(&dir.path().join("inventory.db"), 1)?;
        let order = super::super::tests::order("op41");
        let send = client("dispatch-1");
        let recovery = client("reconcile-1");
        let call = |who: &Caller, verb, body: &Value| {
            svc.handle(
                who.clone(),
                "POST",
                &format!("/v1alpha1/inventory/{verb}"),
                body.clone(),
            )
        };
        let mut wrong_role = send.clone();
        wrong_role.role = "gateway".into();
        let mut foreign = send.clone();
        foreign.tenant = "other".into();
        for who in [wrong_role, foreign, client("another"), recovery.clone()] {
            assert_eq!(call(&who, "deliver", &order)?.0, 403);
        }
        assert_eq!(call(&send, "lookup", &order)?.0, 404);
        assert_eq!(call(&send, "close", &order)?.0, 403);
        assert_eq!(call(&send, "snapshot", &json!({}))?.0, 403);
        let (status, marker) = call(&recovery, "close", &order)?;
        assert_eq!(status, 200);
        assert_eq!(call(&send, "deliver", &order)?.0, 409);
        assert_eq!(call(&send, "lookup", &order)?.1, marker);
        let cursor = call(&recovery, "snapshot", &json!({}))?.1;
        let page = json!({"cursor":cursor});
        assert_eq!(call(&send, "list", &page)?.0, 403);
        assert_eq!(
            call(&recovery, "list", &page)?.1["receipts"],
            json!([marker])
        );
        let mut foreign = page;
        foreign["cursor"]["tenant"] = json!("other");
        assert_eq!(call(&recovery, "list", &foreign)?.0, 403);
        Ok(())
    }

    #[test]
    fn old_process_and_old_credential_both_lose_access_on_rotation() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let path = dir.path().join("inventory.db");
        let stale = service(&path, 1)?;
        let current = service(&path, 2)?;
        let call = |s: &Service, name: &str, generation: i64| {
            let mut order = super::super::tests::order("op41");
            order["generation"] = json!(generation);
            s.handle(client(name), "POST", "/v1alpha1/inventory/deliver", order)
        };
        assert_eq!(call(&stale, "dispatch-1", 1)?.0, 409);
        assert_eq!(call(&stale, "dispatch-1", 2)?.0, 403);
        assert_eq!(call(&current, "dispatch-1", 2)?.0, 403);
        assert_eq!(call(&current, "dispatch-2", 1)?.0, 403);
        assert_eq!(call(&current, "dispatch-2", 2)?.0, 200);
        Ok(())
    }
}
