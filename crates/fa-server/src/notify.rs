//! Notifier glue: builds `fa-notify`'s [`Notifier`] from the settings (SMTP,
//! VAPID key in the secrets table), and lets plugins notify through the host's
//! observer seam. Outside delivery runs in the notifier's worker, started in
//! `main`.

use std::sync::Arc;

use fa_core::Timestamp;
use fa_host::{NoticeError, NoticeSeverity, PluginNotice};
use fa_notify::smtp::SmtpSender;
use fa_notify::webpush::{Vapid, WebPushSender};
use fa_notify::{Clock, Config, Notification, Notifier, NotifyError, Severity};
use fa_store::Store;

use crate::config::Settings;

/// Why the notifier could not be built.
#[derive(Debug, thiserror::Error)]
pub enum BuildError {
    /// The VAPID key could not be read or created.
    #[error("web push key: {0}")]
    Vapid(#[from] fa_notify::webpush::WebPushError),
    /// The SMTP settings are not usable.
    #[error("email settings: {0}")]
    Smtp(String),
    /// The push client could not be built.
    #[error("web push client: {0}")]
    Push(String),
}

/// Builds the notifier. Email is on only when `FA_SMTP_HOST` is set; web push
/// is always on (its key is created on first start).
pub async fn build(
    store: Store,
    settings: &Settings,
    clock: Clock,
    now: Timestamp,
) -> Result<Notifier, BuildError> {
    let mut config = Config::new(
        settings.server.timezone,
        settings.server.public_url.as_str().trim_end_matches('/'),
    );
    if let Some(smtp) = &settings.smtp {
        let sender = SmtpSender::new(smtp).map_err(BuildError::Smtp)?;
        config.email = Some(Arc::new(sender));
    }
    let vapid = Vapid::load_or_create(&store, now).await?;
    config.vapid_public_key = Some(vapid.public_key());
    let sender = WebPushSender::new(
        vapid,
        settings.server.public_url.as_str().to_owned(),
        clock.clone(),
    )
    .map_err(BuildError::Push)?;
    config.push = Some(Arc::new(sender));
    Ok(Notifier::new(store, config, clock))
}

/// Turns a plugin's checked notice into a notification for its subject.
pub(crate) async fn deliver_plugin_notice(
    notifier: &Notifier,
    notice: &PluginNotice,
) -> Result<(), NoticeError> {
    let n = Notification {
        severity: match notice.severity {
            NoticeSeverity::Info => Severity::Info,
            NoticeSeverity::ActionNeeded => Severity::ActionNeeded,
            NoticeSeverity::Urgent => Severity::Urgent,
        },
        title: notice.title.clone(),
        body: notice.body.clone(),
        data_class: notice.data_class,
        source: notice.plugin.to_string(),
        category: Some(notice.family.clone()),
        link: notice.link.clone(),
        public_title: None,
    };
    match notifier.notify_subject(&notice.subject, &n).await {
        Ok(_) => Ok(()),
        Err(NotifyError::Invalid(reason)) => Err(NoticeError::Failed(reason)),
        Err(e) => {
            // The error never carries item text.
            tracing::error!(plugin = %notice.plugin, error = %e, "plugin notification failed");
            Err(NoticeError::Failed(
                "notification could not be stored".into(),
            ))
        }
    }
}
