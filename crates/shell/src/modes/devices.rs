//! Serialize changes so a quick switch cannot capture a half-applied mode as the user's baseline.
use crate::{audio, brightness};
use gtk::{gio, glib};
use kit::modes::Mode;
use serde::{Deserialize, Serialize};

#[derive(Clone, Default, PartialEq)]
pub(super) struct Targets {
    output: Option<String>,
    volume: Option<u8>,
    mute: bool,
    light: Option<u8>,
}

impl From<Option<&Mode>> for Targets {
    fn from(mode: Option<&Mode>) -> Self {
        mode.map(|m| Self { output: m.output.clone(), volume: m.volume, mute: m.mute_mic, light: m.brightness }).unwrap_or_default()
    }
}

#[derive(Default, Serialize, Deserialize)]
struct Original {
    output: Option<String>,
    volume: Option<(String, f64)>,
    mic: Option<String>,
    light: Option<(String, u32)>,
}

fn path() -> std::path::PathBuf { glib::user_runtime_dir().join("digit-mode-devices.json") }

fn device(input: bool) -> Option<(String, audio::Channel)> {
    let mix = audio::mix(input)?;
    mix.device_id.zip(mix.device)
}

impl Targets {
    fn volume_for(&self, device: &str) -> Option<u8> {
        self.volume.filter(|_| self.output.as_deref().is_none_or(|id| id == device))
    }
}

impl Original {
    fn save(&self) -> bool {
        serde_json::to_vec(self).ok().is_some_and(|data| kit::atomic::write(&path(), data).is_ok())
    }

    fn playback(&mut self, next: &Targets) {
        if let Some((id, level)) = self.volume.take()
            && let Some((current, ch)) = device(false) && current == id {
            audio::set_channel(false, true, &ch, Some(level), None);
        }
        if let Some(id) = self.output.take() { audio::set_default(false, &id); }
        if let Some(id) = &next.output && let Some(old) = audio::devices(false).into_iter().find(|d| d.default).map(|d| d.name) && &old != id {
            self.output = Some(old);
            if !self.save() || !audio::set_default(false, id) { self.output = None; }
        }
        // If the chosen headphones disappeared, do not change the speakers instead.
        if next.volume.is_some() && let Some((id, ch)) = device(false) && let Some(percent) = next.volume_for(&id) {
            self.volume = Some((id, ch.level));
            if !self.save() || !audio::set_channel(false, true, &ch, Some(f64::from(percent.min(100)) / 100.0), None) {
                self.volume = None;
            }
        }
        self.save();
    }

    fn microphone(&mut self, mute: bool) {
        // Only unmute the microphone the mode actually muted.
        if !mute {
            if let Some(id) = self.mic.take() && let Some((current, ch)) = device(true) && current == id && ch.muted {
                audio::set_channel(true, true, &ch, None, Some(false));
            }
        } else if self.mic.is_none() && let Some((id, ch)) = device(true) && !ch.muted {
            self.mic = Some(id);
            if !self.save() || !audio::set_channel(true, true, &ch, None, Some(true)) { self.mic = None; }
        }
        self.save();
    }

    async fn display(&mut self, next: Option<u8>) {
        let Some((name, now, max)) = gio::spawn_blocking(brightness::mode_screen).await.ok().flatten() else { return };
        if let Some(percent) = next {
            if self.light.as_ref().is_some_and(|(saved, _)| saved != &name) { return; }
            self.light.get_or_insert((name.clone(), now));
            let level = (f64::from(max) * f64::from(percent.clamp(1, 100)) / 100.0).round() as u32;
            if self.save() { brightness::screen_level(&name, level.max(1)).await; }
        } else if let Some((id, level)) = &self.light && &name == id && brightness::screen_level(id, *level).await {
            self.light = None;
            self.save();
        }
    }
}

thread_local! {
    static TX: async_channel::Sender<Targets> = {
        let (tx, rx) = async_channel::unbounded::<Targets>();
        glib::spawn_future_local(async move {
            let mut saved: Original = std::fs::read(path()).ok().and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or_default();
            let mut last = Targets::default();
            while let Ok(mut next) = rx.recv().await {
                while let Ok(newer) = rx.try_recv() { next = newer; }
                if next.light != last.light || (last.light.is_none() && saved.light.is_some()) {
                    saved.display(next.light).await;
                }
                let playback = next.output != last.output || next.volume != last.volume
                    || (last.output.is_none() && last.volume.is_none() && (saved.output.is_some() || saved.volume.is_some()));
                let microphone = next.mute != last.mute || (!last.mute && saved.mic.is_some());
                if playback || microphone {
                    let target = next.clone();
                    let Ok(result) = gio::spawn_blocking(move || {
                        if microphone && target.mute { saved.microphone(true); }
                        if playback { saved.playback(&target); }
                        if microphone && !target.mute { saved.microphone(false); }
                        saved
                    }).await else { break };
                    saved = result;
                }
                last = next;
                if saved.output.is_none() && saved.mic.is_none() && saved.volume.is_none() && saved.light.is_none() {
                    let _ = std::fs::remove_file(path());
                }
            }
        });
        tx
    };
}

pub(super) fn apply(old: Option<&Mode>, new: Option<&Mode>, startup: bool) {
    let target = Targets::from(new);
    if Targets::from(old) != target || (startup && path().exists()) {
        TX.with(|tx| { let _ = tx.try_send(target); });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_unavailable_output_never_applies_its_volume_to_another_device() {
        let mut target = Targets { volume: Some(85), ..Default::default() };
        assert_eq!(target.volume_for("speakers"), Some(85));
        target.output = Some("headphones".into());
        assert_eq!(target.volume_for("speakers"), None);
        assert_eq!(target.volume_for("headphones"), Some(85));
    }
}
