//! faststart-bot — Telegram bot that remuxes incoming .mp4 files with
//! `-movflags +faststart` (moves the moov atom to the front for streaming).
//!
//! Send it an .mp4 (as a file/document or as a video), it runs
//! `ffmpeg -i in -c copy -movflags +faststart out` and sends the result back.

use anyhow::{Context, Result};
use teloxide::dispatching::UpdateFilterExt;
use teloxide::net::Download;
use teloxide::payloads::{SendDocumentSetters, SendMessageSetters};
use teloxide::prelude::*;
use teloxide::types::{FileId, InputFile, MediaKind, MessageKind, ReplyParameters};
use teloxide::utils::command::BotCommands;
use tokio::fs::File as TokioFile;

#[derive(BotCommands, Clone, Debug, PartialEq, Eq)]
#[command(rename_rule = "lowercase", description = "These commands are supported:")]
pub enum Command {
    #[command(description = "show this help text.")]
    Help,
    #[command(description = "what this bot does.")]
    Start,
}

#[tokio::main]
async fn main() -> Result<()> {
    let _ = dotenvy::dotenv();
    tracing_subscriber::fmt()
        .with_env_filter(
            tracing_subscriber::EnvFilter::try_from_default_env()
                .unwrap_or_else(|_| tracing_subscriber::EnvFilter::new("info,teloxide=info")),
        )
        .init();

    let token =
        std::env::var("TELOXIDE_TOKEN").context("TELOXIDE_TOKEN must be set (.env or environment)")?;
    let bot = Bot::new(token);

    if let Err(err) = publish_bot_metadata(&bot).await {
        tracing::warn!(?err, "failed to publish bot metadata on startup");
    }

    let handler = Update::filter_message().branch(
        dptree::entry()
            .branch(
                dptree::entry()
                    .filter_command::<Command>()
                    .endpoint(handle_command),
            )
            .branch(dptree::endpoint(handle_media)),
    );

    tracing::info!("starting long-polling dispatcher");
    Dispatcher::builder(bot, handler)
        .default_handler(|_| async {})
        .error_handler(LoggingErrorHandler::with_custom_text(
            "an error in the update handler",
        ))
        .enable_ctrlc_handler()
        .build()
        .dispatch()
        .await;

    Ok(())
}

async fn publish_bot_metadata(bot: &Bot) -> Result<()> {
    use teloxide::payloads::{SetMyDescriptionSetters, SetMyShortDescriptionSetters};
    bot.set_my_commands(Command::bot_commands()).await?;
    bot.set_my_short_description()
        .short_description("Remuxes your .mp4 files with +faststart for instant streaming.")
        .await?;
    bot.set_my_description()
        .description(
            "Send me an .mp4 (as a file or a video) and I'll move its moov atom to the \
             front (-movflags +faststart, stream copy — no re-encode) and send it back.",
        )
        .await?;
    Ok(())
}

async fn handle_command(bot: Bot, msg: Message, cmd: Command) -> Result<()> {
    let text = match cmd {
        Command::Help => Command::descriptions().to_string(),
        Command::Start => "Send me an .mp4 (as a file or a video). I'll remux it with \
             +faststart — moov atom moved to the front, stream-copied, no re-encode — \
             and send the fixed file back."
            .to_string(),
    };
    bot.send_message(msg.chat.id, text)
        .reply_parameters(ReplyParameters::new(msg.id))
        .await?;
    Ok(())
}

/// Pull an mp4 file_id + a sensible output name out of a message, if present.
fn extract_mp4(msg: &Message) -> Option<(String, String)> {
    let MessageKind::Common(common) = &msg.kind else {
        return None;
    };
    match &common.media_kind {
        MediaKind::Document(d) => {
            let name = d.document.file_name.clone().unwrap_or_default();
            let mime_ok = d
                .document
                .mime_type
                .as_ref()
                .map(|m| m.essence_str() == "video/mp4")
                .unwrap_or(false);
            if mime_ok || name.to_lowercase().ends_with(".mp4") {
                Some((d.document.file.id.0.clone(), out_name(&name)))
            } else {
                None
            }
        }
        // A Telegram "video" is an mp4; remux it too. file_name is usually absent.
        MediaKind::Video(v) => {
            let name = v.video.file_name.clone().unwrap_or_default();
            Some((v.video.file.id.0.clone(), out_name(&name)))
        }
        _ => None,
    }
}

/// `clip.mp4` -> `clip.faststart.mp4`; empty -> `faststart.mp4`.
fn out_name(input: &str) -> String {
    let stem = input.strip_suffix(".mp4").or_else(|| input.strip_suffix(".MP4"));
    match stem {
        Some(s) if !s.is_empty() => format!("{s}.faststart.mp4"),
        _ => "faststart.mp4".to_string(),
    }
}

async fn handle_media(bot: Bot, msg: Message) -> Result<()> {
    let Some((file_id, out_filename)) = extract_mp4(&msg) else {
        // Only nag in private chats; stay silent in groups.
        if msg.chat.is_private() {
            bot.send_message(
                msg.chat.id,
                "Send me an .mp4 (as a file or a video) and I'll faststart it.",
            )
            .reply_parameters(ReplyParameters::new(msg.id))
            .await?;
        }
        return Ok(());
    };

    if let Err(err) = process(&bot, &msg, &file_id, &out_filename).await {
        tracing::error!(?err, "faststart processing failed");
        let _ = bot
            .send_message(msg.chat.id, format!("Couldn't process that one: {err}"))
            .reply_parameters(ReplyParameters::new(msg.id))
            .await;
    }
    Ok(())
}

async fn process(bot: &Bot, msg: &Message, file_id: &str, out_filename: &str) -> Result<()> {
    // Scratch dir per job; dropped (deleted) at the end.
    let dir = tempdir_unique()?;
    let in_path = dir.join("in.mp4");
    let out_path = dir.join("out.mp4");

    // Download.
    let tg_file = bot.get_file(FileId(file_id.to_owned())).await.context("get_file")?;
    let mut dst = TokioFile::create(&in_path).await.context("create input file")?;
    bot.download_file(&tg_file.path, &mut dst)
        .await
        .context("download_file (public Bot API caps downloads at 20 MiB)")?;
    drop(dst);

    // Remux: stream-copy, moov atom to the front. No re-encode.
    let status = tokio::process::Command::new("ffmpeg")
        .args(["-hide_banner", "-loglevel", "error", "-y", "-i"])
        .arg(&in_path)
        .args(["-c", "copy", "-movflags", "+faststart"])
        .arg(&out_path)
        .status()
        .await
        .context("spawn ffmpeg")?;
    if !status.success() {
        anyhow::bail!("ffmpeg exited with {status}");
    }

    bot.send_document(msg.chat.id, InputFile::file(&out_path).file_name(out_filename.to_owned()))
        .reply_parameters(ReplyParameters::new(msg.id))
        .await
        .context("send_document (public Bot API caps uploads at 50 MiB)")?;

    let _ = tokio::fs::remove_dir_all(&dir).await;
    Ok(())
}

/// Unique scratch dir under the system temp dir. ponytail: PID+nanos is unique
/// enough for a single-replica bot; no tempfile crate needed.
fn tempdir_unique() -> Result<std::path::PathBuf> {
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    let dir = std::env::temp_dir().join(format!("faststart-{}-{nanos}", std::process::id()));
    std::fs::create_dir_all(&dir).context("create scratch dir")?;
    Ok(dir)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn out_name_rules() {
        assert_eq!(out_name("clip.mp4"), "clip.faststart.mp4");
        assert_eq!(out_name("Clip.MP4"), "Clip.faststart.mp4");
        assert_eq!(out_name(""), "faststart.mp4");
        assert_eq!(out_name(".mp4"), "faststart.mp4");
        assert_eq!(out_name("no-ext"), "faststart.mp4");
    }
}
