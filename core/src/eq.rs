//! 10-band equalizer configuration and presets, matching `EqualizerManager.swift` in Ampfin iOS/Mac.

use serde::{Deserialize, Serialize};

pub const BAND_FREQS: [u32; 10] = [32, 64, 125, 250, 500, 1000, 2000, 4000, 8000, 16000];
pub const BAND_LABELS: [&str; 10] = ["32", "64", "125", "250", "500", "1K", "2K", "4K", "8K", "16K"];
pub const MIN_GAIN: f32 = -12.0;
pub const MAX_GAIN: f32 = 12.0;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum EqPreset {
    #[default]
    Flat,
    BassBoost,
    TrebleBoost,
    Vocal,
    Rock,
    Pop,
    Jazz,
    Classical,
    Electronic,
    #[serde(rename = "hiphop")]
    HipHop,
    Acoustic,
    Custom,
}

impl EqPreset {
    pub const ALL: [EqPreset; 12] = [
        EqPreset::Flat,
        EqPreset::BassBoost,
        EqPreset::TrebleBoost,
        EqPreset::Vocal,
        EqPreset::Rock,
        EqPreset::Pop,
        EqPreset::Jazz,
        EqPreset::Classical,
        EqPreset::Electronic,
        EqPreset::HipHop,
        EqPreset::Acoustic,
        EqPreset::Custom,
    ];

    pub fn label(self) -> &'static str {
        match self {
            EqPreset::Flat => "Piatto",
            EqPreset::BassBoost => "Bassi potenziati",
            EqPreset::TrebleBoost => "Alti potenziati",
            EqPreset::Vocal => "Voce",
            EqPreset::Rock => "Rock",
            EqPreset::Pop => "Pop",
            EqPreset::Jazz => "Jazz",
            EqPreset::Classical => "Classica",
            EqPreset::Electronic => "Elettronica",
            EqPreset::HipHop => "Hip-Hop",
            EqPreset::Acoustic => "Acustica",
            EqPreset::Custom => "Personalizzato",
        }
    }

    pub fn gains(self) -> Option<[f32; 10]> {
        Some(match self {
            EqPreset::Flat => [0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0],
            EqPreset::BassBoost => [8.0, 6.0, 4.0, 2.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0],
            EqPreset::TrebleBoost => [0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 2.0, 4.0, 6.0, 8.0],
            EqPreset::Vocal => [-2.0, -1.0, 0.0, 2.0, 5.0, 5.0, 3.0, 1.0, 0.0, -1.0],
            EqPreset::Rock => [5.0, 4.0, 2.0, 0.0, -1.0, 0.0, 2.0, 4.0, 5.0, 6.0],
            EqPreset::Pop => [-1.0, 1.0, 3.0, 4.0, 3.0, 0.0, -1.0, 1.0, 2.0, 3.0],
            EqPreset::Jazz => [3.0, 2.0, 0.0, 1.0, -1.0, -1.0, 0.0, 1.0, 3.0, 4.0],
            EqPreset::Classical => [4.0, 3.0, 1.0, 0.0, -1.0, -1.0, 0.0, 2.0, 3.0, 4.0],
            EqPreset::Electronic => [6.0, 5.0, 3.0, 0.0, -2.0, 0.0, 1.0, 3.0, 5.0, 6.0],
            EqPreset::HipHop => [7.0, 6.0, 4.0, 1.0, 0.0, -1.0, 1.0, 0.0, 2.0, 3.0],
            EqPreset::Acoustic => [3.0, 2.0, 0.0, 1.0, 2.0, 1.0, 0.0, 1.0, 2.0, 2.0],
            EqPreset::Custom => return None,
        })
    }
}

impl std::fmt::Display for EqPreset {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.label())
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct EqConfig {
    #[serde(default)]
    pub enabled: bool,
    #[serde(default)]
    pub preset: EqPreset,
    #[serde(default)]
    pub gains: [f32; 10],
}

impl Default for EqConfig {
    fn default() -> Self {
        Self { enabled: false, preset: EqPreset::Flat, gains: [0.0; 10] }
    }
}

impl EqConfig {
    pub fn apply_preset(&mut self, preset: EqPreset) {
        self.preset = preset;
        if let Some(gains) = preset.gains() {
            self.gains = gains;
        }
    }

    pub fn set_band(&mut self, index: usize, gain: f32) {
        if index < 10 {
            self.gains[index] = gain.clamp(MIN_GAIN, MAX_GAIN);
            self.preset = EqPreset::Custom;
        }
    }

    pub fn reset_flat(&mut self) {
        self.apply_preset(EqPreset::Flat);
    }

    /// Gains to actually send to the audio engine (all 0 when bypassed).
    pub fn effective_gains(&self) -> [f64; 10] {
        if !self.enabled {
            return [0.0; 10];
        }
        let mut out = [0.0; 10];
        for (o, &g) in out.iter_mut().zip(self.gains.iter()) {
            *o = g.clamp(MIN_GAIN, MAX_GAIN) as f64;
        }
        out
    }
}
