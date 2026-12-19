import { invoke } from "@tauri-apps/api/core";

export type SoundId = "chime" | "soft_bell" | "rising_two_note" | "success_arpeggio";

export interface SoundSettings {
  enabled: boolean;
  soundId: SoundId;
  /** 0-100 */
  volume: number;
  /** Filename inside the app-managed sounds folder, or null for built-ins. */
  customSoundPath: string | null;
}

export interface PlayResult {
  ok: boolean;
  error?: string;
}

interface Note {
  freq: number;
  start: number;
  duration: number;
  peak: number;
  endFreq?: number;
}

const BUILTIN_SOUNDS: Record<SoundId, Note[]> = {
  chime: [
    { freq: 523.25, start: 0, duration: 0.18, peak: 0.16, endFreq: 680.2 },
    { freq: 659.25, start: 0.08, duration: 0.24, peak: 0.16, endFreq: 857.2 },
    { freq: 783.99, start: 0.15, duration: 0.34, peak: 0.18, endFreq: 1019.2 },
  ],
  soft_bell: [
    { freq: 392.0, start: 0, duration: 1.0, peak: 0.13, endFreq: 349.23 },
  ],
  rising_two_note: [
    { freq: 523.25, start: 0, duration: 0.18, peak: 0.15, endFreq: 680.2 },
    { freq: 659.25, start: 0.13, duration: 0.32, peak: 0.18, endFreq: 857.2 },
  ],
  success_arpeggio: [
    { freq: 523.25, start: 0, duration: 0.22, peak: 0.15, endFreq: 680.2 },
    { freq: 659.25, start: 0.12, duration: 0.24, peak: 0.16, endFreq: 857.2 },
    { freq: 783.99, start: 0.24, duration: 0.28, peak: 0.17, endFreq: 1019.2 },
    { freq: 1046.5, start: 0.4, duration: 0.42, peak: 0.18, endFreq: 1360.8 },
  ],
};

const UPLOAD_COOLDOWN_MS = 250;

type Voice = {
  source: AudioScheduledSourceNode;
  gain: GainNode;
  stop: () => void;
};

export class SoundEngine {
  private ctx: AudioContext | null = null;
  private voices: Voice[] = [];
  private customBuffers = new Map<string, AudioBuffer>();
  private lastUploadAt = 0;

  private context(): AudioContext | null {
    const AudioCtor =
      window.AudioContext ??
      (window as unknown as { webkitAudioContext?: typeof AudioContext }).webkitAudioContext;
    if (!AudioCtor) return null;
    if (!this.ctx || this.ctx.state === "closed") {
      this.ctx = new AudioCtor();
    }
    return this.ctx;
  }

  private async readyContext(): Promise<AudioContext | null> {
    const ctx = this.context();
    if (!ctx) return null;
    if (ctx.state === "suspended") {
      try {
        await ctx.resume();
      } catch {
        return null;
      }
    }
    return ctx.state === "running" ? ctx : null;
  }

  private track(source: AudioScheduledSourceNode, gain: GainNode): Voice {
    const voice: Voice = {
      source,
      gain,
      stop: () => {
        try {
          source.stop();
        } catch {
          // Already stopped.
        }
        try {
          gain.disconnect();
        } catch {
          // Already disconnected.
        }
      },
    };
    this.voices.push(voice);
    source.onended = () => {
      this.voices = this.voices.filter((v) => v !== voice);
      try {
        gain.disconnect();
      } catch {
        // Already disconnected.
      }
    };
    return voice;
  }

  private playPattern(pattern: Note[], volume: number): boolean {
    const ctx = this.ctx;
    if (!ctx) return false;
    const startAt = ctx.currentTime + 0.01;
    const volumeGain = Math.max(0, Math.min(1, volume / 100));

    for (const note of pattern) {
      const start = startAt + note.start;
      const osc = ctx.createOscillator();
      const gain = ctx.createGain();
      osc.type = "sine";
      osc.frequency.setValueAtTime(note.freq, start);
      if (note.endFreq) {
        osc.frequency.exponentialRampToValueAtTime(note.endFreq, start + note.duration);
      }

      const peak = Math.max(0.0002, note.peak * volumeGain);
      gain.gain.setValueAtTime(0.0001, start);
      gain.gain.exponentialRampToValueAtTime(peak, start + 0.012);
      gain.gain.exponentialRampToValueAtTime(0.0001, start + note.duration);

      osc.connect(gain);
      gain.connect(ctx.destination);
      osc.start(start);
      osc.stop(start + note.duration + 0.03);
      this.track(osc, gain);
    }
    return true;
  }

  private playBuffer(buffer: AudioBuffer, volume: number): boolean {
    const ctx = this.ctx;
    if (!ctx) return false;
    const startAt = ctx.currentTime + 0.01;
    const volumeGain = Math.max(0, Math.min(1, volume / 100));
    const duration = Math.max(0.03, buffer.duration);

    const source = ctx.createBufferSource();
    source.buffer = buffer;
    const gain = ctx.createGain();
    gain.gain.setValueAtTime(0.0001, startAt);
    gain.gain.exponentialRampToValueAtTime(Math.max(0.0002, volumeGain), startAt + 0.012);
    gain.gain.setValueAtTime(
      Math.max(0.0002, volumeGain),
      startAt + Math.max(0.03, duration - 0.04),
    );
    gain.gain.exponentialRampToValueAtTime(0.0001, startAt + duration);

    source.connect(gain);
    gain.connect(ctx.destination);
    source.start(startAt);
    source.stop(startAt + duration + 0.03);
    this.track(source, gain);
    return true;
  }

  private async loadCustom(fileName: string): Promise<AudioBuffer> {
    const cached = this.customBuffers.get(fileName);
    if (cached) return cached;
    const ctx = await this.readyContext();
    if (!ctx) throw new Error("The audio engine is not available.");
    const bytes = await invoke<number[]>("read_custom_sound", { fileName });
    const buffer = await ctx.decodeAudioData(new Uint8Array(bytes).buffer);
    if (buffer.duration > 10) {
      throw new Error("Custom sounds must be 10 seconds or shorter.");
    }
    this.customBuffers.set(fileName, buffer);
    return buffer;
  }

  /**
   * Play the selected sound after a successful upload. Custom failures fall
   * back to the built-in selection so one bad file never silences the chime.
   */
  async playUpload(settings: SoundSettings): Promise<boolean> {
    if (!settings.enabled || settings.volume <= 0) return false;
    if (!(await this.readyContext())) return false;
    const now = performance.now();
    if (now - this.lastUploadAt < UPLOAD_COOLDOWN_MS) return false;
    this.lastUploadAt = now;

    try {
      if (settings.customSoundPath) {
        try {
          const custom = await this.loadCustom(settings.customSoundPath);
          if (custom) return this.playBuffer(custom, settings.volume);
        } catch {
          // Fall through to the built-in sound so a bad custom file never
          // silences an otherwise successful upload.
        }
      }
      const pattern = BUILTIN_SOUNDS[settings.soundId] ?? BUILTIN_SOUNDS.chime;
      return this.playPattern(pattern, settings.volume);
    } catch {
      return false;
    }
  }

  /** Preview always works, even when the master toggle is off. */
  async playPreview(settings: SoundSettings): Promise<PlayResult> {
    this.stop();
    if (settings.volume <= 0) {
      return { ok: false, error: "Volume is set to 0. Raise it to test a sound." };
    }
    if (!(await this.readyContext())) {
      return {
        ok: false,
        error: "The audio engine could not start. Try again.",
      };
    }
    try {
      if (settings.customSoundPath) {
        const custom = await this.loadCustom(settings.customSoundPath);
        return { ok: this.playBuffer(custom, settings.volume) };
      }
      const pattern = BUILTIN_SOUNDS[settings.soundId] ?? BUILTIN_SOUNDS.chime;
      return { ok: this.playPattern(pattern, settings.volume) };
    } catch (e) {
      return {
        ok: false,
        error: e instanceof Error ? e.message : "The sound could not be played in this browser.",
      };
    }
  }

  stop(): void {
    for (const voice of this.voices) voice.stop();
    this.voices = [];
  }
}

export const soundEngine = new SoundEngine();