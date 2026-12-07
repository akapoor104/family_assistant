//! Creating the first admin at install time (DESIGN_SPEC section 3).

use fa_core::{MemberId, Mode, Role, Timestamp};
use fa_store::{Member, NewMember, Store, StoreError};

/// If the family has no members yet, adds `email` as an admin and returns
/// them. Does nothing once anyone exists, so it is safe on every start.
pub async fn ensure_first_admin(
    store: &Store,
    email: &str,
    name: &str,
    now: Timestamp,
) -> Result<Option<Member>, StoreError> {
    if !store.members().list().await?.is_empty() {
        return Ok(None);
    }
    let member = store
        .members()
        .insert(
            NewMember {
                id: new_member_id()?,
                name: name.to_owned(),
                role: Role::Admin,
                mode: Mode::Standard,
                birth_year: None,
                email: Some(email.to_owned()),
            },
            now,
        )
        .await?;
    Ok(Some(member))
}

/// `m_` followed by 16 random hex digits.
pub fn new_member_id() -> Result<MemberId, StoreError> {
    let mut bytes = [0u8; 8];
    getrandom::fill(&mut bytes).map_err(|_| StoreError::Random)?;
    let body: String = bytes.iter().map(|b| format!("{b:02x}")).collect();
    MemberId::parse(format!("m_{body}")).map_err(|_| StoreError::Corrupt("generated member id"))
}

#[cfg(test)]
mod tests {
    use chrono::DateTime;
    use fa_store::MasterKey;

    use super::*;

    #[tokio::test]
    async fn creates_admin_only_when_empty() {
        let store = Store::open_in_memory(&MasterKey::from_bytes([1; 32]))
            .await
            .unwrap();
        let now = DateTime::parse_from_rfc3339("2026-12-06T10:00:00Z").unwrap();
        let admin = ensure_first_admin(&store, "Admin@Example.org", "Parent", now)
            .await
            .unwrap()
            .unwrap();
        assert_eq!(admin.role, Role::Admin);
        assert_eq!(admin.email.as_deref(), Some("admin@example.org"));
        assert_eq!(admin.id.as_str().len(), 18);
        assert!(
            ensure_first_admin(&store, "other@example.org", "Other", now)
                .await
                .unwrap()
                .is_none()
        );
        assert_eq!(store.members().list().await.unwrap().len(), 1);
    }
}
