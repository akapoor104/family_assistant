//! `fa-cli admin grant <email>`: make someone an admin from the server's own
//! console, for when every admin is locked out (DESIGN_SPEC section 10).
//!
//! It works straight on the database, like `restore`, so it needs the data
//! folder and the master key file and nothing from the running server. The
//! person still signs in with Google; this only puts their email on the
//! allow-list with the admin role.

use std::path::Path;

use anyhow::{Context, Result, bail};
use fa_core::{MemberId, Mode, Role, Timestamp};
use fa_store::{NewMember, Store};

use crate::archive::DB_FILE;
use crate::keyfile;

/// What `grant` did.
#[derive(Debug, PartialEq, Eq)]
pub enum Outcome {
    /// A new member was added as an admin.
    Created(MemberId),
    /// An existing adult was promoted.
    Promoted(MemberId),
    /// They were already an admin.
    AlreadyAdmin(MemberId),
}

/// Makes the member with `email` an admin, adding them if there is none.
pub async fn grant(store: &Store, email: &str, now: Timestamp) -> Result<Outcome> {
    let email = email.trim().to_lowercase();
    let valid = email
        .split_once('@')
        .is_some_and(|(local, domain)| !local.is_empty() && domain.contains('.'))
        && !email.chars().any(char::is_whitespace);
    if !valid {
        bail!("{email:?} is not an email address");
    }
    if let Some(member) = store.members().by_email(&email).await? {
        return match member.role {
            Role::Admin => Ok(Outcome::AlreadyAdmin(member.id)),
            Role::Adult => {
                store
                    .members()
                    .set_role(&member.id, Role::Admin, now)
                    .await?;
                Ok(Outcome::Promoted(member.id))
            }
            Role::Child => bail!("that email belongs to a child profile, which cannot be an admin"),
        };
    }
    let name = email.split('@').next().unwrap_or("Admin").to_owned();
    let id = new_member_id()?;
    store
        .members()
        .insert(
            NewMember {
                id: id.clone(),
                name,
                role: Role::Admin,
                mode: Mode::Standard,
                birth_year: None,
                email: Some(email),
            },
            now,
        )
        .await?;
    Ok(Outcome::Created(id))
}

fn new_member_id() -> Result<MemberId> {
    let mut bytes = [0u8; 8];
    getrandom::fill(&mut bytes).map_err(|e| anyhow::anyhow!("random source unavailable: {e}"))?;
    let body: String = bytes.iter().map(|b| format!("{b:02x}")).collect();
    Ok(MemberId::parse(format!("m_{body}"))?)
}

/// Opens the data folder's database with the master key and runs [`grant`].
pub async fn run(data_dir: &Path, key_file: &Path, email: &str) -> Result<Outcome> {
    let db = data_dir.join(DB_FILE);
    if !db.exists() {
        bail!(
            "no database at {}: check --data-dir (the server's data folder)",
            db.display()
        );
    }
    let key = keyfile::read(key_file)?;
    let store = Store::open(&db, &key)
        .await
        .context("opening the database with the master key")?;
    drop(key);
    let outcome = grant(&store, email, chrono::Utc::now().fixed_offset()).await;
    store.close().await;
    outcome
}

#[cfg(test)]
mod tests {
    use chrono::DateTime;
    use fa_store::MasterKey;

    use super::*;

    fn now() -> Timestamp {
        DateTime::parse_from_rfc3339("2026-12-07T10:00:00Z").unwrap()
    }

    async fn store() -> Store {
        Store::open_in_memory(&MasterKey::from_bytes([5; 32]))
            .await
            .unwrap()
    }

    async fn add(store: &Store, id: &str, role: Role, email: &str) -> MemberId {
        let id = MemberId::parse(id).unwrap();
        store
            .members()
            .insert(
                NewMember {
                    id: id.clone(),
                    name: "X".into(),
                    role,
                    mode: Mode::Standard,
                    birth_year: None,
                    email: Some(email.into()),
                },
                now(),
            )
            .await
            .unwrap();
        id
    }

    #[tokio::test]
    async fn creates_an_admin_for_an_unknown_email() {
        let store = store().await;
        let Outcome::Created(id) = grant(&store, " New.Admin@Example.org ", now())
            .await
            .unwrap()
        else {
            panic!("expected Created");
        };
        let m = store.members().get(&id).await.unwrap().unwrap();
        assert_eq!(m.role, Role::Admin);
        assert_eq!(m.email.as_deref(), Some("new.admin@example.org"));
        assert_eq!(m.name, "new.admin");
        assert_eq!(id.as_str().len(), 18);
    }

    #[tokio::test]
    async fn promotes_an_adult_and_is_idempotent_for_admins() {
        let store = store().await;
        let id = add(&store, "m_nan", Role::Adult, "nan@example.org").await;
        assert_eq!(
            grant(&store, "NAN@example.org", now()).await.unwrap(),
            Outcome::Promoted(id.clone())
        );
        assert_eq!(
            store.members().get(&id).await.unwrap().unwrap().role,
            Role::Admin
        );
        assert_eq!(
            grant(&store, "nan@example.org", now()).await.unwrap(),
            Outcome::AlreadyAdmin(id)
        );
        assert_eq!(store.members().list().await.unwrap().len(), 1);
    }

    #[tokio::test]
    async fn refuses_children_and_non_emails() {
        let store = store().await;
        add(&store, "m_kit", Role::Child, "kit@example.org").await;
        assert!(grant(&store, "kit@example.org", now()).await.is_err());
        for bad in ["", "nan", "a@b", "a b@c.de", "@x.org"] {
            assert!(grant(&store, bad, now()).await.is_err(), "{bad}");
        }
        assert_eq!(store.members().list().await.unwrap().len(), 1);
    }
}
