//! Workspace logos (llm-docs/DECISIONS.md, D53). The colors and the rest of the look are part of
//! the workspace's own update ([`crate::admin::update_workspace`]); an image is uploaded on its
//! own.
//!
//! **Storage.** One PNG per workspace and kind in `workspace_logos`, made from what was uploaded
//! (the original is not kept): a `mark` is a square of [`MARK_SIZE_PX`], a `wordmark` is scaled to
//! fit [`WORDMARK_MAX_WIDTH_PX`] by [`WORDMARK_MAX_HEIGHT_PX`]. As with avatars, the version only
//! rises, so a cached `?v=` URL cannot show another image than the one it was cached for; the
//! number clients use is in the workspace's branding, which is why an upload or a removal appends
//! `WorkspaceUpdated` in the transaction that made it.
//!
//! **Who sees it.** Members of the workspace, and, for the default workspace, anyone, but only
//! while its owners show their branding on the sign-in screen (otherwise the same `not_found`).

use axum::body::Body;
use axum::http::HeaderName;
use axum::http::header::{
    CACHE_CONTROL, CONTENT_LENGTH, CONTENT_SECURITY_POLICY, CONTENT_TYPE, ETAG, IF_NONE_MATCH,
    X_CONTENT_TYPE_OPTIONS,
};

const X_ROBOTS_TAG: HeaderName = HeaderName::from_static("x-robots-tag");
use axum::http::{HeaderMap, HeaderValue, StatusCode};
use axum::response::{IntoResponse, Response};
use lazy_domain::attachment::{MAX_IMAGE_PIXELS, is_previewable, sniff_media_type};
use lazy_domain::branding::{
    LogoKind, MARK_SIZE_PX, MAX_LOGO_UPLOAD_BYTES, WORDMARK_MAX_HEIGHT_PX, WORDMARK_MAX_WIDTH_PX,
    WorkspaceBranding,
};
use lazy_domain::{UserId, WorkspaceId};
use lazy_protocol::{ErrorCode, Event, Workspace};
use sqlx::PgPool;
use sqlx::types::Json;

use crate::app::AppState;
use crate::attachments::{self, images};
use crate::error::AppError;
use crate::events::{self, Audience, PendingEvent};
use crate::{access, admin, profile};

fn too_large() -> AppError {
    AppError::new(
        ErrorCode::PayloadTooLarge,
        format!("a logo can be at most {MAX_LOGO_UPLOAD_BYTES} bytes"),
    )
}

fn not_found() -> AppError {
    AppError::not_found("logo not found")
}

/// `PUT /v1/workspaces/{id}/logo/{kind}`: sets a logo from the image in the body. Admins and
/// owners only, checked before anything is read. The body is read up to the limit and the decoding
/// runs on the blocking pool behind the thumbnail semaphore, as for avatars. The same image again
/// changes nothing.
pub async fn set_logo(
    state: &AppState,
    actor: UserId,
    workspace: WorkspaceId,
    kind: LogoKind,
    headers: &HeaderMap,
    body: Body,
) -> Result<Workspace, AppError> {
    {
        let mut conn = state.pool.acquire().await?;
        admin::require_manager(&mut conn, workspace, actor).await?;
    }
    let declared = headers
        .get(CONTENT_LENGTH)
        .and_then(|value| value.to_str().ok())
        .and_then(|value| value.parse::<u64>().ok());
    if declared.is_some_and(|length| length > MAX_LOGO_UPLOAD_BYTES as u64) {
        return Err(too_large());
    }
    let bytes: std::sync::Arc<[u8]> = profile::read_capped(body, MAX_LOGO_UPLOAD_BYTES, too_large)
        .await?
        .into();
    let png = {
        let _slot = state
            .attachments
            .thumbnail_slots
            .acquire()
            .await
            .map_err(|_| AppError::internal("the image decoder is shut down"))?;
        decode_logo(bytes, kind).await?
    };
    apply(&state.pool, Some(actor), workspace, kind, Some(png)).await
}

/// Turns an uploaded image into the stored PNG for `kind`, on the blocking pool. The caller holds
/// a thumbnail slot when it is serving a request.
async fn decode_logo(bytes: std::sync::Arc<[u8]>, kind: LogoKind) -> Result<Vec<u8>, AppError> {
    let media_type = sniff_media_type(&bytes[..bytes.len().min(32)])
        .filter(|media| is_previewable(media))
        .ok_or_else(|| {
            AppError::new(
                ErrorCode::UnsupportedMedia,
                "a logo must be a PNG, JPEG, GIF or WebP image",
            )
        })?;
    tokio::task::spawn_blocking(move || {
        let open = || {
            Ok(
                Box::new(std::io::Cursor::new(std::sync::Arc::clone(&bytes)))
                    as Box<dyn attachments::store::BlockingSource>,
            )
        };
        match kind {
            LogoKind::Mark => {
                images::avatar_image(media_type, MAX_IMAGE_PIXELS, MARK_SIZE_PX, open)
            }
            LogoKind::Wordmark => images::fit_image(
                media_type,
                MAX_IMAGE_PIXELS,
                WORDMARK_MAX_WIDTH_PX,
                WORDMARK_MAX_HEIGHT_PX,
                open,
            ),
        }
    })
    .await
    .map_err(|e| AppError::internal(format!("image decoding failed: {e}")))?
    .map_err(|images::Refused(why)| AppError::new(ErrorCode::UnsupportedMedia, why))
}

/// `DELETE /v1/workspaces/{id}/logo/{kind}`. Removing what is not there changes nothing.
pub async fn remove_logo(
    pool: &PgPool,
    actor: UserId,
    workspace: WorkspaceId,
    kind: LogoKind,
) -> Result<Workspace, AppError> {
    apply(pool, Some(actor), workspace, kind, None).await
}

async fn apply(
    pool: &PgPool,
    actor: Option<UserId>,
    workspace: WorkspaceId,
    kind: LogoKind,
    png: Option<Vec<u8>>,
) -> Result<Workspace, AppError> {
    let mut tx = pool.begin().await?;
    admin::lock_workspace(&mut tx, workspace).await?;
    if let Some(actor) = actor {
        admin::require_manager(&mut tx, workspace, actor).await?;
    }
    let current = admin::load_workspace(&mut tx, workspace).await?;
    let stored: Option<(i32, bool)> = sqlx::query_as(
        "SELECT version, (png IS NOT NULL AND png IS NOT DISTINCT FROM $3) FROM workspace_logos \
         WHERE workspace_id = $1 AND kind = $2",
    )
    .bind(workspace.as_uuid())
    .bind(kind.as_str())
    .bind(&png)
    .fetch_optional(&mut *tx)
    .await?;
    let had = current.branding.logo_version(kind);
    let version = match png {
        None if had == 0 => return Ok(current),
        None => {
            // The row stays, without its image, to remember the highest version used.
            sqlx::query(
                "UPDATE workspace_logos SET png = NULL, updated_at = now() \
                 WHERE workspace_id = $1 AND kind = $2",
            )
            .bind(workspace.as_uuid())
            .bind(kind.as_str())
            .execute(&mut *tx)
            .await?;
            0
        }
        Some(_) if matches!(stored, Some((_, true))) && had != 0 => return Ok(current),
        Some(png) => {
            let next = stored
                .map_or(Some(1), |(highest, _)| highest.checked_add(1))
                .ok_or_else(|| AppError::internal("logo version overflow"))?;
            sqlx::query(
                "INSERT INTO workspace_logos (workspace_id, kind, version, png) \
                 VALUES ($1, $2, $3, $4) \
                 ON CONFLICT (workspace_id, kind) DO UPDATE \
                 SET version = EXCLUDED.version, png = EXCLUDED.png, updated_at = now()",
            )
            .bind(workspace.as_uuid())
            .bind(kind.as_str())
            .bind(next)
            .bind(&png)
            .execute(&mut *tx)
            .await?;
            u32::try_from(next).map_err(|_| AppError::internal("logo version overflow"))?
        }
    };
    let mut branding = current.branding;
    match kind {
        LogoKind::Mark => branding.mark_version = version_u32(version)?,
        LogoKind::Wordmark => branding.wordmark_version = version_u32(version)?,
    }
    set_branding(&mut tx, workspace, branding).await?;
    let updated = Workspace {
        branding,
        ..current
    };
    events::append_all(
        &mut tx,
        workspace,
        vec![PendingEvent {
            kind: "workspace_updated",
            conversation_id: None,
            operation_id: None,
            audience: Audience::Workspace,
            event: Event::WorkspaceUpdated {
                workspace: updated.clone(),
            },
        }],
    )
    .await?;
    tx.commit().await?;
    Ok(updated)
}

/// The file names a deployment's brand directory may hold (D54).
const SEED_FILE: &str = "branding.json";
const IMAGE_EXTENSIONS: [&str; 4] = ["png", "jpg", "jpeg", "webp"];

fn seed_image(dir: &std::path::Path, stem: &str) -> Option<std::path::PathBuf> {
    IMAGE_EXTENSIONS
        .iter()
        .map(|extension| dir.join(format!("{stem}.{extension}")))
        .find(|path| path.is_file())
}

/// Brands the default workspace from a directory (`LAZY_BRAND_DIR`): `branding.json` (a
/// serialized [`WorkspaceBranding`]; its logo versions are ignored) and optional `mark.*` and
/// `wordmark.*` images. Applied once: only while the workspace has never been branded, so a
/// restart changes nothing and an owner's later edits are never overwritten. Everything is
/// checked before anything is written, so a bad file stops the server with a reason and leaves
/// no half-applied look. Returns whether it applied.
pub async fn seed_from_dir(pool: &PgPool, dir: &std::path::Path) -> Result<bool, AppError> {
    let invalid = |why: String| {
        AppError::internal(format!(
            "LAZY_BRAND_DIR {}: {why}; the server did not start",
            dir.display()
        ))
    };
    let file = dir.join(SEED_FILE);
    let mut branding = match tokio::fs::read(&file).await {
        Ok(bytes) => serde_json::from_slice::<WorkspaceBranding>(&bytes)
            .map_err(|e| invalid(format!("{SEED_FILE} is not a branding file ({e})")))?,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => WorkspaceBranding::default(),
        Err(e) => return Err(invalid(format!("cannot read {SEED_FILE} ({e})"))),
    };
    branding
        .validate()
        .map_err(|why| invalid(format!("{SEED_FILE}: {why}")))?;
    branding.mark_version = 0;
    branding.wordmark_version = 0;
    let mut logos = Vec::new();
    for (kind, stem) in [(LogoKind::Mark, "mark"), (LogoKind::Wordmark, "wordmark")] {
        let Some(path) = seed_image(dir, stem) else {
            continue;
        };
        let bytes = tokio::fs::read(&path)
            .await
            .map_err(|e| invalid(format!("cannot read {} ({e})", path.display())))?;
        if bytes.len() > MAX_LOGO_UPLOAD_BYTES {
            return Err(invalid(format!("{} is too large", path.display())));
        }
        let png = decode_logo(bytes.into(), kind)
            .await
            .map_err(|e| invalid(format!("{}: {}", path.display(), e.to_api_error().message)))?;
        logos.push((kind, png));
    }

    let Some(workspace) = sqlx::query_scalar::<_, uuid::Uuid>(
        "SELECT id FROM workspaces WHERE created_by IS NULL ORDER BY created_at, id LIMIT 1",
    )
    .fetch_optional(pool)
    .await?
    .map(WorkspaceId::from_uuid) else {
        tracing::warn!("LAZY_BRAND_DIR is set but there is no default workspace to brand");
        return Ok(false);
    };
    let mut tx = pool.begin().await?;
    admin::lock_workspace(&mut tx, workspace).await?;
    let current = admin::load_workspace(&mut tx, workspace).await?;
    // Any change an owner made, or an earlier seed, wins over the file.
    if current.branding != WorkspaceBranding::default() {
        return Ok(false);
    }
    for (kind, png) in logos {
        let version: i32 = sqlx::query_scalar(
            "INSERT INTO workspace_logos (workspace_id, kind, version, png) \
             VALUES ($1, $2, 1, $3) \
             ON CONFLICT (workspace_id, kind) DO UPDATE \
             SET version = workspace_logos.version + 1, png = EXCLUDED.png, updated_at = now() \
             RETURNING version",
        )
        .bind(workspace.as_uuid())
        .bind(kind.as_str())
        .bind(&png)
        .fetch_one(&mut *tx)
        .await?;
        match kind {
            LogoKind::Mark => branding.mark_version = version_u32(version)?,
            LogoKind::Wordmark => branding.wordmark_version = version_u32(version)?,
        }
    }
    if branding == WorkspaceBranding::default() {
        return Ok(false);
    }
    set_branding(&mut tx, workspace, branding).await?;
    events::append_all(
        &mut tx,
        workspace,
        vec![PendingEvent {
            kind: "workspace_updated",
            conversation_id: None,
            operation_id: None,
            audience: Audience::Workspace,
            event: Event::WorkspaceUpdated {
                workspace: Workspace {
                    branding,
                    ..current
                },
            },
        }],
    )
    .await?;
    tx.commit().await?;
    Ok(true)
}

fn version_u32<T: TryInto<u32>>(value: T) -> Result<u32, AppError> {
    value
        .try_into()
        .map_err(|_| AppError::internal("logo version overflow"))
}

async fn set_branding(
    conn: &mut sqlx::PgConnection,
    workspace: WorkspaceId,
    branding: WorkspaceBranding,
) -> Result<(), AppError> {
    sqlx::query("UPDATE workspaces SET branding = $2 WHERE id = $1")
        .bind(workspace.as_uuid())
        .bind(Json(branding))
        .execute(conn)
        .await?;
    Ok(())
}

/// `GET /v1/workspaces/{id}/logo/{kind}` for a member of the workspace.
pub async fn download_logo(
    pool: &PgPool,
    viewer: UserId,
    workspace: WorkspaceId,
    kind: LogoKind,
    requested_version: Option<u32>,
    headers: &HeaderMap,
) -> Result<Response, AppError> {
    {
        let mut conn = pool.acquire().await?;
        access::require_member(&mut conn, workspace, viewer)
            .await
            .map_err(|_| not_found())?;
    }
    serve(pool, workspace, kind, requested_version, headers, "private").await
}

/// Serves the current logo as a PNG. The image is always the current one; when `?v=` is the
/// current version the answer is cacheable for good, otherwise it revalidates by `ETag`.
/// `visibility` is `private` for members and `public` for the sign-in screen.
pub(crate) async fn serve(
    pool: &PgPool,
    workspace: WorkspaceId,
    kind: LogoKind,
    requested_version: Option<u32>,
    headers: &HeaderMap,
    visibility: &str,
) -> Result<Response, AppError> {
    // One statement, so the version and the image are the same ones. The version a client knows
    // is the one in the branding; a row that disagrees is a removed or half-made logo.
    let stored: Option<(i32, Vec<u8>)> = sqlx::query_as(
        "SELECT l.version, l.png FROM workspace_logos l JOIN workspaces w ON w.id = l.workspace_id \
         WHERE l.workspace_id = $1 AND l.kind = $2 AND l.png IS NOT NULL \
           AND COALESCE((w.branding ->> ($2 || '_version'))::int, 0) = l.version",
    )
    .bind(workspace.as_uuid())
    .bind(kind.as_str())
    .fetch_optional(pool)
    .await?;
    let (version, png) = stored.ok_or_else(not_found)?;
    let etag = format!("\"{version}\"");
    // What the sign-in screen shows is public only while the owners say so (D54): it always
    // revalidates, so unticking the box stops it at once, and it is kept out of search results.
    let public = visibility == "public";
    let immutable =
        !public && requested_version.and_then(|v| i32::try_from(v).ok()) == Some(version);
    let mut response_headers = HeaderMap::new();
    let mut put = |name, value: &str| {
        if let Ok(value) = HeaderValue::from_str(value) {
            response_headers.insert(name, value);
        }
    };
    put(ETAG, &etag);
    put(
        CACHE_CONTROL,
        &if immutable {
            format!("{visibility}, max-age=31536000, immutable")
        } else {
            format!("{visibility}, no-cache")
        },
    );
    put(X_CONTENT_TYPE_OPTIONS, "nosniff");
    if public {
        put(X_ROBOTS_TAG, "noindex, nofollow");
    }
    put(CONTENT_SECURITY_POLICY, "default-src 'none'; sandbox");
    if headers
        .get(IF_NONE_MATCH)
        .is_some_and(|value| attachments::etag_matches(value, &etag))
    {
        return Ok((StatusCode::NOT_MODIFIED, response_headers).into_response());
    }
    put(CONTENT_TYPE, "image/png");
    put(CONTENT_LENGTH, &png.len().to_string());
    Ok((StatusCode::OK, response_headers, png).into_response())
}
