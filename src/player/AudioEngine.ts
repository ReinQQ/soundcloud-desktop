import Hls, { type HlsConfig } from 'hls.js';
import type { Track, Playlist, StreamResolution } from '../types.ts';
import { scResolveStream, scClearStreamCache, updateDiscordRpc, clearDiscordRpc, onTrayPlayPause, onTrayNextTrack, logFrontendError } from '../ipc.ts';
import { showToast } from '../components/Toast.ts';

declare global {
  interface Window {
    __sc_audio_engine?: AudioEngine;
  }
}

export type RepeatMode = 'off' | 'all' | 'one';

export const DEFAULT_COVER_PLACEHOLDER = `data:image/svg+xml;charset=utf-8,${encodeURIComponent(
  `<svg xmlns="http://www.w3.org/2000/svg" width="300" height="300" viewBox="0 0 300 300"><defs><linearGradient id="g" x1="0%" y1="0%" x2="100%" y2="100%"><stop offset="0%" stop-color="#18181b"/><stop offset="100%" stop-color="#27272a"/></linearGradient></defs><rect width="300" height="300" rx="14" fill="url(#g)"/><path d="M125 195a20 20 0 1 1-20-20c2.7 0 5.2.5 7.5 1.5V110a5 5 0 0 1 3.8-4.9l70-17.5a5 5 0 0 1 6.2 4.9v72.5a20 20 0 1 1-20-20c2.7 0 5.2.5 7.5 1.5v-51.4l-55 13.8V195z" fill="#ffffff" fill-opacity="0.18"/></svg>`
)}`;

function resizeArtwork(url: string | null | undefined, size: 't500x500' | 't300x300'): string | null {
  if (!url) return null;
  if (url.includes('default_avatar')) return DEFAULT_COVER_PLACEHOLDER;
  return url
    .replace(/-large\./, `-${size}.`)
    .replace(/-badge\./, `-${size}.`)
    .replace(/-small\./, `-${size}.`)
    .replace(/-t(?:300x300|500x500)\./, `-${size}.`);
}

export function toHighResArtwork(url?: string | null): string | null {
  return resizeArtwork(url, 't500x500');
}

export function toThumbnailArtwork(url?: string | null): string | null {
  return resizeArtwork(url, 't300x300');
}

export function getPlaylistCover(
  pl?: (Partial<Playlist> & { computed_artwork_url?: string | null; calculated_artwork_url?: string | null }) | null,
  thumbnail: boolean = false
): string {
  if (!pl) return DEFAULT_COVER_PLACEHOLDER;
  const resolve = thumbnail ? toThumbnailArtwork : toHighResArtwork;
  const directArt = resolve(pl.artwork_url);
  if (directArt && directArt !== DEFAULT_COVER_PLACEHOLDER) return directArt;

  const computedArt = resolve(pl.computed_artwork_url || pl.calculated_artwork_url);
  if (computedArt && computedArt !== DEFAULT_COVER_PLACEHOLDER) return computedArt;

  if (Array.isArray(pl.tracks) && pl.tracks.length > 0) {
    for (const t of pl.tracks) {
      const trackArt = resolve(t?.artwork_url) || resolve(t?.user?.avatar_url);
      if (trackArt && trackArt !== DEFAULT_COVER_PLACEHOLDER) return trackArt;
    }
  }

  const userAvatar = resolve(pl.user?.avatar_url);
  if (userAvatar && userAvatar !== DEFAULT_COVER_PLACEHOLDER) return userAvatar;

  return DEFAULT_COVER_PLACEHOLDER;
}

type AudioListener = () => void;

function isAbortError(err: unknown): boolean {
  if (!err || typeof err !== 'object') return false;
  return (err as { name?: string }).name === 'AbortError';
}

export class AudioEngine {
  private static instance: AudioEngine;
  private static trayListenersInitialized = false;

  private audio: HTMLAudioElement;
  private audioListenersAbort: AbortController | null = null;
  private hls: Hls | null = null;
  private playSeq: number = 0;
  private lastVerifiedPlaySeq: number = -1;

  public currentTrack: Track | null = null;
  public currentCollectionId: number | string | null = null;
  public queue: Track[] = [];
  public originalQueue: Track[] = [];
  public queueIndex: number = -1;

  public isPlaying: boolean = false;
  public currentTime: number = 0;
  public duration: number = 0;
  public volume: number = 0.8;
  public isMuted: boolean = false;

  public shuffle: boolean = false;
  public repeat: RepeatMode = 'off';

  private listeners: Set<AudioListener> = new Set();
  private lastRpcSyncTime: number = 0;
  private startupWatchdogTimer: ReturnType<typeof setTimeout> | null = null;
  private consecutiveSkipCount: number = 0;

  private constructor() {
    this.audio = new Audio();
    this.audio.preload = 'auto';
    this.audio.crossOrigin = 'anonymous';

    const savedVol = localStorage.getItem('sc_volume');
    if (savedVol !== null) {
      const v = parseFloat(savedVol);
      if (!isNaN(v) && v >= 0 && v <= 1) {
        this.volume = v;
      }
    }
    this.audio.volume = this.volume;
    this.audio.muted = false;

    this.attachAudioListeners(this.audio);
    this.initMediaSession();
    this.initTrayListeners();

    window.__sc_audio_engine = this;
  }

  public static getInstance(): AudioEngine {
    if (!AudioEngine.instance) {
      if (window.__sc_audio_engine) {
        AudioEngine.instance = window.__sc_audio_engine;
      } else {
        AudioEngine.instance = new AudioEngine();
      }
    }
    return AudioEngine.instance;
  }

  public subscribe(listener: AudioListener): () => void {
    this.listeners.add(listener);
    return () => this.listeners.delete(listener);
  }

  private notify(): void {
    for (const listener of this.listeners) {
      listener();
    }
  }

  private detachAudioListeners(): void {
    if (this.audioListenersAbort) {
      this.audioListenersAbort.abort();
      this.audioListenersAbort = null;
    }
  }

  private attachAudioListeners(audio: HTMLAudioElement): void {
    this.detachAudioListeners();
    const controller = new AbortController();
    this.audioListenersAbort = controller;
    const { signal } = controller;

    const isStale = (): boolean => audio !== this.audio;

    audio.addEventListener('play', () => {
      if (isStale()) return;
      if (this.hls && !this.hls.loadingEnabled) {
        this.hls.startLoad();
      }
      this.isPlaying = true;
      this.syncDiscordRpc();
      this.notify();
    }, { signal });

    audio.addEventListener('playing', () => {
      if (isStale()) return;
      this.clearStartupWatchdog();
      this.consecutiveSkipCount = 0;
      this.isPlaying = true;
      this.syncDiscordRpc();
      this.notify();
    }, { signal });

    audio.addEventListener('pause', () => {
      if (isStale()) return;
      this.clearStartupWatchdog();
      this.hls?.stopLoad();
      if (audio.currentSrc || this.hls) {
        this.isPlaying = false;
        this.syncDiscordRpc();
        this.notify();
      }
    }, { signal });

    audio.addEventListener('waiting', () => {
      if (isStale()) return;
    }, { signal });

    audio.addEventListener('canplay', () => {
      if (isStale()) return;
    }, { signal });

    audio.addEventListener('loadedmetadata', () => {
      if (isStale()) return;
      if (audio.duration && !isNaN(audio.duration) && isFinite(audio.duration)) {
        this.duration = audio.duration;
        this.notify();
      }
    }, { signal });

    audio.addEventListener('durationchange', () => {
      if (isStale()) return;
      if (audio.duration && !isNaN(audio.duration) && isFinite(audio.duration)) {
        this.duration = audio.duration;
      }
      this.notify();
    }, { signal });

    audio.addEventListener('volumechange', () => {
      if (isStale()) return;
      this.isMuted = audio.muted || audio.volume === 0;
      this.notify();
    }, { signal });

    audio.addEventListener('seeked', () => {
      if (isStale()) return;
      this.currentTime = audio.currentTime;
      this.syncDiscordRpc();
      this.notify();
    }, { signal });

    audio.addEventListener('timeupdate', () => {
      if (isStale()) return;
      const activeSeq = this.playSeq;
      if (audio.currentTime > 0.2) {
        this.clearStartupWatchdog();
        this.consecutiveSkipCount = 0;
        if (this.currentTrack && this.lastVerifiedPlaySeq !== activeSeq) {
          this.lastVerifiedPlaySeq = activeSeq;
          logFrontendError('info', `[AudioEngine] Track ${this.currentTrack.id} ("${this.currentTrack.title}") audio playback verified running (currentTime=${audio.currentTime.toFixed(2)}s)`).catch(() => {});
        }
      }
      this.currentTime = audio.currentTime;
      this.notify();

      const now = Date.now();
      if (now - this.lastRpcSyncTime > 15000) {
        this.syncDiscordRpc();
      }
    }, { signal });

    audio.addEventListener('ended', () => {
      if (isStale()) return;
      this.clearStartupWatchdog();
      if (this.repeat === 'off' && this.queueIndex + 1 >= this.queue.length) {
        this.isPlaying = false;
        this.syncDiscordRpc();
      }
      this.handleTrackEnded();
    }, { signal });

    audio.addEventListener('error', () => {
      if (isStale()) return;
      if (!audio.currentSrc && !audio.getAttribute('src') && !this.hls) {
        return;
      }
      const err = audio.error;
      const seq = this.playSeq;
      const msg = `Audio element error: code=${err?.code}, message=${err?.message}, current src=${audio.src}`;
      console.error(msg);
      logFrontendError('error', msg).catch(() => {});
      if (this.currentTrack) {
        scClearStreamCache(this.currentTrack.id).catch(() => {});
        this.handlePlaybackFailure(this.currentTrack.id, 'Audio element error', seq);
      }
    }, { signal });
  }

  private initMediaSession(): void {
    if (!('mediaSession' in navigator)) return;

    navigator.mediaSession.setActionHandler('play', () => this.resume());
    navigator.mediaSession.setActionHandler('pause', () => this.pause());
    navigator.mediaSession.setActionHandler('previoustrack', () => this.prev());
    navigator.mediaSession.setActionHandler('nexttrack', () => this.next());
    navigator.mediaSession.setActionHandler('seekto', (details) => {
      if (details.seekTime !== undefined) {
        this.seek(details.seekTime);
      }
    });
  }

  private initTrayListeners(): void {
    if (AudioEngine.trayListenersInitialized) return;
    AudioEngine.trayListenersInitialized = true;
    onTrayPlayPause(() => this.togglePlay()).catch(() => {});
    onTrayNextTrack(() => this.next()).catch(() => {});
  }

  private clearStartupWatchdog(): void {
    if (this.startupWatchdogTimer !== null) {
      clearTimeout(this.startupWatchdogTimer);
      this.startupWatchdogTimer = null;
    }
  }

  private destroyHls(): void {
    if (this.hls) {
      this.hls.stopLoad();
      this.hls.detachMedia();
      this.hls.destroy();
      this.hls = null;
    }
  }

  private async resetAudioElement(forceRecreate: boolean = false): Promise<void> {
    this.destroyHls();
    this.detachAudioListeners();

    const oldAudio = this.audio;
    const hadMediaKeys = Boolean(oldAudio.mediaKeys);

    oldAudio.pause();
    oldAudio.removeAttribute('src');
    oldAudio.load();

    // Chromium WebView2 throws InvalidStateError if setMediaKeys() is called on an element that held an EME session.
    if (forceRecreate || hadMediaKeys) {
      const savedVolume = oldAudio.volume;
      const savedMuted = oldAudio.muted;
      const savedPlaybackRate = oldAudio.playbackRate;

      const freshAudio = new Audio();
      freshAudio.crossOrigin = 'anonymous';
      freshAudio.preload = 'auto';
      freshAudio.volume = savedVolume;
      freshAudio.muted = savedMuted;
      freshAudio.playbackRate = savedPlaybackRate;
      this.audio = freshAudio;
      this.attachAudioListeners(this.audio);

      if (hadMediaKeys && typeof oldAudio.setMediaKeys === 'function') {
        await oldAudio.setMediaKeys(null).catch(() => {});
      }
    } else {
      this.attachAudioListeners(this.audio);
    }
  }

  private handlePlaybackFailure(trackId: number, message: string, seq?: number): void {
    if (seq !== undefined && seq !== this.playSeq) {
      return;
    }
    this.clearStartupWatchdog();
    scClearStreamCache(trackId).catch(() => {});

    if (!this.currentTrack || this.currentTrack.id !== trackId) {
      return;
    }

    console.warn(`Playback failed for track ${trackId}: ${message}`);
    logFrontendError('warn', `Playback failed for track ${trackId}: ${message}`).catch(() => {});

    void this.resetAudioElement(false);

    const isProtected = message.includes('Protected stream') || message.includes('DRM not supported');
    const isGoPlus = message.toLowerCase().includes('go+');
    const toastMsg = isProtected
      ? 'Protected stream (DRM not supported in WebView2)'
      : isGoPlus
        ? 'SoundCloud Go+ track (subscription required)'
        : 'Track unavailable, skipping...';

    const MAX_AUTO_SKIPS = 2;
    if (this.queue.length > 1 && this.consecutiveSkipCount < MAX_AUTO_SKIPS) {
      if (this.consecutiveSkipCount === 0 || isGoPlus || isProtected) {
        showToast(toastMsg);
      }
      this.consecutiveSkipCount++;

      const nextIndex = this.queueIndex + 1;
      if (nextIndex < this.queue.length) {
        this.queueIndex = nextIndex;
        void this.playTrack(this.queue[this.queueIndex], undefined, undefined, this.currentCollectionId ?? undefined, true);
      } else if (this.repeat === 'all') {
        this.queueIndex = 0;
        void this.playTrack(this.queue[0], undefined, undefined, this.currentCollectionId ?? undefined, true);
      } else {
        this.isPlaying = false;
        this.consecutiveSkipCount = 0;
        this.notify();
      }
    } else {
      showToast(isProtected ? 'Protected stream (DRM not supported in WebView2)' : isGoPlus ? 'SoundCloud Go+ track (subscription required)' : 'Unable to play tracks from this selection');
      this.isPlaying = false;
      this.consecutiveSkipCount = 0;
      this.notify();
    }
  }

  public async playTrack(
    track: Track,
    newQueue?: Track[],
    index?: number,
    collectionId?: number | string,
    isAutoSkip?: boolean
  ): Promise<void> {
    const seq = ++this.playSeq;
    this.clearStartupWatchdog();

    if (!isAutoSkip) {
      this.consecutiveSkipCount = 0;
    }

    if (collectionId !== undefined) {
      this.currentCollectionId = collectionId;
    } else if (newQueue) {
      this.currentCollectionId = null;
    }

    if (newQueue && newQueue.length > 0) {
      this.originalQueue = [...newQueue];
      if (this.shuffle) {
        this.queue = this.createShuffledQueue(newQueue, track);
        this.queueIndex = 0;
      } else {
        this.queue = [...newQueue];
        this.queueIndex = index !== undefined && index >= 0 ? index : this.queue.findIndex(t => t.id === track.id);
        if (this.queueIndex < 0) this.queueIndex = 0;
      }
    } else if (this.queue.length === 0) {
      this.queue = [track];
      this.originalQueue = [track];
      this.queueIndex = 0;
    }

    this.currentTrack = track;
    this.currentTime = 0;
    this.duration = track.duration ? track.duration / 1000 : 0;
    this.isPlaying = true;
    this.notify();

    await this.resetAudioElement(false);
    if (seq !== this.playSeq) return;

    if ('mediaSession' in navigator) {
      const highResArt = toHighResArtwork(track.artwork_url);
      navigator.mediaSession.metadata = new MediaMetadata({
        title: track.title,
        artist: track.user?.username || 'SoundCloud',
        artwork: highResArt ? [{ src: highResArt, sizes: '500x500', type: 'image/jpeg' }] : [],
      });
    }

    const trackIdToWatch = track.id;
    this.startupWatchdogTimer = setTimeout(() => {
      if (seq !== this.playSeq) return;
      if (this.currentTrack?.id === trackIdToWatch && (this.currentTime === 0 || this.audio.readyState < 3)) {
        console.warn(`Startup watchdog timeout (6s) on track ${trackIdToWatch}: readyState=${this.audio.readyState}, currentTime=${this.currentTime}`);
        this.handlePlaybackFailure(trackIdToWatch, 'Startup watchdog timeout (6s)', seq);
      }
    }, 6000);

    try {
      const resolution: StreamResolution = await scResolveStream(track.id);
      if (seq !== this.playSeq) return;

      await this.loadStreamSource(resolution, seq);
      if (seq !== this.playSeq) return;

      const nextIdx = this.queueIndex + 1;
      if (nextIdx < this.queue.length && this.queue[nextIdx]) {
        scResolveStream(this.queue[nextIdx].id).catch(() => {});
      }
    } catch (err: unknown) {
      if (seq !== this.playSeq) return;
      console.error('Failed to resolve stream for track:', track.id, err);
      const errMsg = err instanceof Error ? err.message : String(err || 'Stream resolution failed');
      logFrontendError('warn', `Failed to resolve stream for track ${track.id}: ${errMsg}`).catch(() => {});
      if (this.currentTrack?.id === trackIdToWatch) {
        this.handlePlaybackFailure(trackIdToWatch, errMsg, seq);
      }
    }
  }

  public async playCollection(collectionId: number | string, tracks: Track[], startIndex: number = 0): Promise<void> {
    this.consecutiveSkipCount = 0;
    this.currentCollectionId = collectionId;
    if (tracks.length === 0) return;
    const startIdx = Math.max(0, Math.min(startIndex, tracks.length - 1));
    await this.playTrack(tracks[startIdx], tracks, startIdx, collectionId);
  }

  public playQueue(tracks: Track[], startIndex: number = 0, collectionId?: number | string): Promise<void> {
    this.consecutiveSkipCount = 0;
    if (tracks.length === 0) return Promise.resolve();
    const startIdx = Math.max(0, Math.min(startIndex, tracks.length - 1));
    return this.playTrack(tracks[startIdx], tracks, startIdx, collectionId);
  }

  public isCollectionPlaying(collectionId: number | string): boolean {
    return this.currentCollectionId !== null && String(this.currentCollectionId) === String(collectionId) && this.isPlaying;
  }

  public isTrackPlaying(trackId: number): boolean {
    return this.currentTrack?.id === trackId && this.isPlaying;
  }

  private async checkWidevineSupport(): Promise<boolean> {
    if (!('requestMediaKeySystemAccess' in navigator)) {
      const msg = 'Widevine EME check failed: navigator.requestMediaKeySystemAccess is unavailable';
      console.warn(msg);
      logFrontendError('warn', msg).catch(() => {});
      return false;
    }
    // Omit strict robustness (SW_SECURE_CRYPTO / HW_SECURE_ALL) so software Widevine CDM works on all devices.
    const config: MediaKeySystemConfiguration[] = [
      {
        initDataTypes: ['cenc'],
        audioCapabilities: [
          { contentType: 'audio/mp4; codecs="mp4a.40.2"' },
          { contentType: 'audio/mp4' },
        ],
      },
    ];
    try {
      await navigator.requestMediaKeySystemAccess('com.widevine.alpha', config);
      return true;
    } catch (e: unknown) {
      const errObj = e as { name?: string; message?: string } | null;
      const errName = errObj?.name || (e instanceof Error ? e.name : 'UnknownError');
      const errMsg = errObj?.message || (e instanceof Error ? e.message : String(e));
      const diag = `Widevine EME check rejected: name=${errName}, message=${errMsg}`;
      console.warn(diag, e);
      logFrontendError('warn', diag).catch(() => {});
      return false;
    }
  }

  private async loadStreamSource(resolution: StreamResolution, seq: number): Promise<void> {
    const { stream_url: streamUrl, protocol, encrypted, license_url } = resolution;

    await this.resetAudioElement(encrypted === true);
    if (seq !== this.playSeq) return;

    let isEmeSupported = false;

    if (encrypted) {
      isEmeSupported = await this.checkWidevineSupport();
      if (seq !== this.playSeq) return;
      logFrontendError('info', `Track ${this.currentTrack?.id} is encrypted. Widevine EME check: supported=${isEmeSupported}, license_url=${license_url || 'none'}`).catch(() => {});
      if (!isEmeSupported) {
        const msg = 'Protected stream (DRM not supported in WebView2)';
        logFrontendError('warn', `Track ${this.currentTrack?.id}: ${msg}`).catch(() => {});
        if (this.currentTrack) {
          this.handlePlaybackFailure(this.currentTrack.id, msg, seq);
        }
        return;
      }
    }

    const isHls = protocol === 'hls' || streamUrl.includes('.m3u8');
    if (isHls && Hls.isSupported()) {
      const hlsConfig: Partial<HlsConfig> & Record<string, unknown> = {
        enableWorker: true,
        lowLatencyMode: true,
        maxBufferLength: 15,
        maxMaxBufferLength: 30,
        maxBufferSize: 12 * 1000 * 1000,
        backBufferLength: 8,
        xhrSetup: (xhr: XMLHttpRequest) => {
          xhr.withCredentials = false;
        },
      };

      if (encrypted && isEmeSupported && license_url) {
        hlsConfig.emeEnabled = true;
        hlsConfig.widevineLicenseUrl = license_url;
        hlsConfig.drmSystems = {
          'com.widevine.alpha': {
            licenseUrl: license_url,
          },
        };
        hlsConfig.requestMediaKeySystemAccessFunc = (keySystem: string, supportedConfigurations: MediaKeySystemConfiguration[]) => {
          if (seq === this.playSeq) {
            logFrontendError('info', `requestMediaKeySystemAccessFunc called for ${keySystem}`).catch(() => {});
          }
          const cleanedConfigs: MediaKeySystemConfiguration[] = supportedConfigurations.map((cfg) => {
            const audioCaps: MediaKeySystemMediaCapability[] =
              cfg.audioCapabilities && cfg.audioCapabilities.length > 0
                ? cfg.audioCapabilities.map((cap) => ({ contentType: cap.contentType }))
                : [
                    { contentType: 'audio/mp4; codecs="mp4a.40.2"' },
                    { contentType: 'audio/mp4' },
                  ];
            return {
              initDataTypes: (cfg.initDataTypes && cfg.initDataTypes.length > 0) ? cfg.initDataTypes : ['cenc'],
              audioCapabilities: audioCaps,
            };
          });
          return navigator.requestMediaKeySystemAccess(keySystem, cleanedConfigs).catch((e: unknown) => {
            if (seq === this.playSeq) {
              const errObj = e as { name?: string; message?: string } | null;
              const errName = errObj?.name || (e instanceof Error ? e.name : 'UnknownError');
              const errMsg = errObj?.message || (e instanceof Error ? e.message : String(e));
              logFrontendError('warn', `requestMediaKeySystemAccess(${keySystem}) failed: name=${errName}, message=${errMsg}`).catch(() => {});
            }
            throw e;
          });
        };
        hlsConfig.licenseXhrSetup = (xhr: XMLHttpRequest, url: string) => {
          if (seq === this.playSeq) {
            logFrontendError('info', `hls.js licenseXhrSetup: sending license request to ${url}`).catch(() => {});
          }
          xhr.responseType = 'arraybuffer';
          xhr.setRequestHeader('Content-Type', 'application/octet-stream');
        };
        hlsConfig.licenseResponseCallback = (xhr: XMLHttpRequest, url: string) => {
          if (seq === this.playSeq) {
            const len = xhr.response ? (xhr.response.byteLength ?? 'ok') : 0;
            logFrontendError('info', `hls.js licenseResponseCallback: received license from ${url} (${len} bytes)`).catch(() => {});
          }
          return xhr.response;
        };
      }

      if (seq !== this.playSeq) return;

      const hls = new Hls(hlsConfig);
      this.hls = hls;
      let networkRetryCount = 0;
      let mediaRetryCount = 0;
      const MAX_HLS_RETRIES = 2;

      hls.loadSource(streamUrl);
      hls.attachMedia(this.audio);
      hls.on(Hls.Events.KEY_LOADED, () => {
        if (seq !== this.playSeq) return;
        logFrontendError('info', `HLS decryption key successfully loaded for track ${this.currentTrack?.id}`).catch(() => {});
      });
      hls.on(Hls.Events.FRAG_BUFFERED, () => {
        if (seq !== this.playSeq) return;
      });
      hls.on(Hls.Events.MANIFEST_PARSED, () => {
        if (seq !== this.playSeq) return;
        this.audio.play().catch((e: unknown) => {
          if (seq !== this.playSeq || isAbortError(e)) return;
          const msg = `Audio play() failed on MANIFEST_PARSED: ${e instanceof Error ? e.message : String(e)}`;
          console.error(msg);
          logFrontendError('error', msg).catch(() => {});
        });
      });
      hls.on(Hls.Events.ERROR, (_, data) => {
        if (seq !== this.playSeq) return;
        const detailsStr = String(data.details);
        if (
          detailsStr === 'aborted' ||
          detailsStr === 'fragLoadAborted' ||
          detailsStr === 'manifestLoadAborted' ||
          detailsStr === 'levelLoadAborted'
        ) {
          return;
        }
        const errObj = data as {
          type: string;
          details: string;
          fatal: boolean;
          reason?: string;
          error?: Error;
          context?: { url?: string };
          response?: { code?: number };
        };
        const reason = errObj.reason || errObj.error?.message || 'none';
        const errDesc = `HLS error: type=${data.type}, details=${data.details}, fatal=${data.fatal}, url=${errObj.context?.url || streamUrl}, responseCode=${errObj.response?.code}, reason=${reason}`;
        console.error(errDesc);
        if (data.fatal) {
          logFrontendError('error', errDesc).catch(() => {});
          switch (data.type) {
            case Hls.ErrorTypes.NETWORK_ERROR:
              if (networkRetryCount < MAX_HLS_RETRIES) {
                networkRetryCount++;
                console.warn(`HLS fatal network error, attempting recovery (attempt ${networkRetryCount}/${MAX_HLS_RETRIES})...`);
                hls.startLoad();
              } else {
                console.error(`HLS fatal network error exceeded max retries (${MAX_HLS_RETRIES}), aborting.`);
                this.destroyHls();
                if (this.currentTrack) {
                  this.handlePlaybackFailure(this.currentTrack.id, `HLS fatal network error: ${data.details}`, seq);
                }
              }
              break;
            case Hls.ErrorTypes.MEDIA_ERROR:
              if (mediaRetryCount < MAX_HLS_RETRIES) {
                mediaRetryCount++;
                console.warn(`HLS fatal media error, attempting recovery (attempt ${mediaRetryCount}/${MAX_HLS_RETRIES})...`);
                hls.recoverMediaError();
              } else {
                console.error(`HLS fatal media error exceeded max retries (${MAX_HLS_RETRIES}), aborting.`);
                this.destroyHls();
                if (this.currentTrack) {
                  this.handlePlaybackFailure(this.currentTrack.id, `HLS fatal media error: ${data.details}`, seq);
                }
              }
              break;
            default:
              console.error('HLS unrecoverable fatal error:', errDesc);
              this.destroyHls();
              if (this.currentTrack) {
                this.handlePlaybackFailure(this.currentTrack.id, `HLS fatal error: ${data.details}`, seq);
              }
              break;
          }
        } else {
          logFrontendError('warn', errDesc).catch(() => {});
        }
      });
    } else {
      if (seq !== this.playSeq) return;
      this.audio.src = streamUrl;
      this.audio.load();
      this.audio.play().catch((e: unknown) => {
        if (seq !== this.playSeq || isAbortError(e)) return;
        const msg = `Audio play() failed for progressive stream: ${e instanceof Error ? e.message : String(e)}`;
        console.error(msg);
        logFrontendError('error', msg).catch(() => {});
      });
    }

    if (seq === this.playSeq) {
      this.syncDiscordRpc();
    }
  }

  public togglePlay(): void {
    this.consecutiveSkipCount = 0;
    if (!this.currentTrack) {
      if (this.queue.length > 0) {
        this.playTrack(this.queue[0]);
      }
      return;
    }

    if (this.isPlaying) {
      this.pause();
    } else {
      this.resume();
    }
  }

  public togglePlayPause(): void {
    this.togglePlay();
  }

  public pause(): void {
    this.clearStartupWatchdog();
    this.hls?.stopLoad();
    this.audio.pause();
    this.isPlaying = false;
    this.notify();
    this.syncDiscordRpc();
  }

  public resume(): void {
    this.consecutiveSkipCount = 0;
    if (!this.currentTrack && this.queue.length > 0) {
      this.playTrack(this.queue[0]);
      return;
    }
    if (this.currentTrack && !this.hls && !this.audio.currentSrc) {
      this.playTrack(this.currentTrack);
      return;
    }
    if (this.hls && !this.hls.loadingEnabled) {
      this.hls.startLoad();
    }
    const resumeSeq = this.playSeq;
    this.audio.play().catch((e: unknown) => {
      if (resumeSeq !== this.playSeq || isAbortError(e)) return;
      console.warn('Play prevented:', e);
    });
    this.isPlaying = true;
    this.notify();
    this.syncDiscordRpc();
  }

  public next(): void {
    this.clearStartupWatchdog();
    this.consecutiveSkipCount = 0;
    if (this.queue.length === 0) return;

    if (this.repeat === 'one') {
      this.seek(0);
      this.resume();
      return;
    }

    const nextIndex = this.queueIndex + 1;
    if (nextIndex < this.queue.length) {
      this.queueIndex = nextIndex;
      void this.playTrack(this.queue[this.queueIndex], undefined, undefined, this.currentCollectionId ?? undefined);
    } else if (this.repeat === 'all') {
      this.queueIndex = 0;
      void this.playTrack(this.queue[0], undefined, undefined, this.currentCollectionId ?? undefined);
    } else {
      this.playSeq++;
      void this.resetAudioElement(false);
      this.currentTime = 0;
      this.isPlaying = false;
      this.notify();
      this.syncDiscordRpc();
    }
  }

  public prev(): void {
    this.clearStartupWatchdog();
    this.consecutiveSkipCount = 0;
    if (this.currentTime > 3) {
      this.seek(0);
      return;
    }

    if (this.queueIndex > 0) {
      this.queueIndex--;
      this.playTrack(this.queue[this.queueIndex], undefined, undefined, this.currentCollectionId ?? undefined);
    } else {
      this.seek(0);
    }
  }

  public seek(seconds: number): void {
    const clamped = Math.max(0, Math.min(seconds, this.duration || 0));
    this.audio.currentTime = clamped;
    this.currentTime = clamped;
    this.notify();
    this.syncDiscordRpc();
  }

  public setVolume(volume: number): void {
    const clamped = Math.max(0, Math.min(1, volume));
    this.volume = clamped;
    this.audio.volume = clamped;
    this.isMuted = clamped === 0;
    this.audio.muted = clamped === 0;
    localStorage.setItem('sc_volume', clamped.toString());
    this.notify();
  }

  public toggleMute(): void {
    if (this.isMuted) {
      this.isMuted = false;
      this.audio.muted = false;
      this.audio.volume = this.volume > 0 ? this.volume : 0.5;
    } else {
      this.isMuted = true;
      this.audio.muted = true;
      this.audio.volume = 0;
    }
    this.notify();
  }

  public toggleShuffle(): void {
    this.shuffle = !this.shuffle;
    if (this.shuffle) {
      if (this.currentTrack) {
        this.queue = this.createShuffledQueue(this.originalQueue, this.currentTrack);
        this.queueIndex = 0;
      }
    } else {
      const curr = this.currentTrack;
      this.queue = [...this.originalQueue];
      this.queueIndex = curr ? this.queue.findIndex(t => t.id === curr.id) : 0;
      if (this.queueIndex < 0) this.queueIndex = 0;
    }
    this.notify();
  }

  private createShuffledQueue(list: Track[], firstTrack: Track): Track[] {
    const others = list.filter(t => t.id !== firstTrack.id);
    for (let i = others.length - 1; i > 0; i--) {
      const j = Math.floor(Math.random() * (i + 1));
      [others[i], others[j]] = [others[j], others[i]];
    }
    return [firstTrack, ...others];
  }

  public cycleRepeat(): void {
    if (this.repeat === 'off') {
      this.repeat = 'all';
    } else if (this.repeat === 'all') {
      this.repeat = 'one';
    } else {
      this.repeat = 'off';
    }
    this.notify();
  }

  private handleTrackEnded(): void {
    if (this.repeat === 'one') {
      this.seek(0);
      this.resume();
    } else {
      this.next();
    }
  }

  public addToQueue(track: Track): void {
    this.queue.push(track);
    this.originalQueue.push(track);
    this.notify();
  }

  public removeFromQueue(index: number): void {
    if (index >= 0 && index < this.queue.length) {
      const removed = this.queue.splice(index, 1)[0];
      const origIdx = this.originalQueue.findIndex(t => t.id === removed.id);
      if (origIdx >= 0) this.originalQueue.splice(origIdx, 1);

      if (index < this.queueIndex) {
        this.queueIndex--;
      } else if (index === this.queueIndex) {
        if (this.queue.length > 0) {
          if (this.queueIndex >= this.queue.length) this.queueIndex = 0;
          void this.playTrack(this.queue[this.queueIndex], undefined, undefined, this.currentCollectionId ?? undefined);
        } else {
          this.playSeq++;
          this.currentTrack = null;
          void this.resetAudioElement(false);
          this.currentTime = 0;
          this.duration = 0;
          this.isPlaying = false;
          this.syncDiscordRpc();
        }
      }
      this.notify();
    }
  }

  public clearQueue(): void {
    if (this.currentTrack) {
      this.queue = [this.currentTrack];
      this.originalQueue = [this.currentTrack];
      this.queueIndex = 0;
    } else {
      this.queue = [];
      this.originalQueue = [];
      this.queueIndex = -1;
    }
    this.notify();
  }

  private syncDiscordRpc(): void {
    this.lastRpcSyncTime = Date.now();
    if (!this.currentTrack) {
      clearDiscordRpc().catch(() => {});
      return;
    }

    updateDiscordRpc({
      title: this.currentTrack.title,
      artist: this.currentTrack.user?.username || 'SoundCloud',
      cover_url: toHighResArtwork(this.currentTrack.artwork_url),
      track_url: this.currentTrack.permalink_url || null,
      is_playing: this.isPlaying,
      elapsed_sec: Math.floor(this.currentTime),
      duration_sec: Math.floor(this.duration),
    }).catch(() => {});
  }
}
