import {
  getSettings,
  saveSettings,
  checkUpdate,
  installUpdate,
  testProxy,
  scLogin,
  scLoginWithToken,
  scLogout,
  scGetMe,
  formatAuthError,
  openExternalUrl,
  onAuthUpdated,
} from '../ipc.ts';
import { LikesStore } from '../state/LikesStore.ts';
import { showToast } from './Toast.ts';
import type { AppSettings, UpdateCheckResponse, User } from '../types.ts';

const SOUNDCLOUD_HOME_URL = 'https://soundcloud.com';
const EYE_ICON = `<svg width="15" height="15" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"><path d="M1 12s4-8 11-8 11 8 11 8-4 8-11 8-11-8-11-8z"></path><circle cx="12" cy="12" r="3"></circle></svg>`;
const EYE_OFF_ICON = `<svg width="15" height="15" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"><path d="M17.94 17.94A10.07 10.07 0 0 1 12 20c-7 0-11-8-11-8a18.45 18.45 0 0 1 5.06-5.94M9.9 4.24A9.12 9.12 0 0 1 12 4c7 0 11 8 11 8a18.5 18.5 0 0 1-2.16 3.19m-6.72-1.07a3 3 0 1 1-4.24-4.24"></path><line x1="1" y1="1" x2="23" y2="23"></line></svg>`;
const EXTERNAL_LINK_ICON = `<svg width="13" height="13" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"><path d="M18 13v6a2 2 0 0 1-2 2H5a2 2 0 0 1-2-2V8a2 2 0 0 1 2-2h6"></path><polyline points="15 3 21 3 21 9"></polyline><line x1="10" y1="14" x2="21" y2="3"></line></svg>`;

function escapeHtml(text: string): string {
  return text
    .replace(/&/g, '&amp;')
    .replace(/</g, '&lt;')
    .replace(/>/g, '&gt;')
    .replace(/"/g, '&quot;')
    .replace(/'/g, '&#39;');
}

export class SettingsModal {
  private element: HTMLElement;
  private settings: AppSettings | null = null;
  private currentUser: User | null = null;
  private authError: string | null = null;
  private isOpen: boolean = false;
  private selectedProtocol: string = 'socks5';
  private tokenVisible: boolean = false;
  private onSettingsUpdated: (settings: AppSettings) => void;

  constructor(onSettingsUpdated: (settings: AppSettings) => void) {
    this.onSettingsUpdated = onSettingsUpdated;
    this.element = document.createElement('div');
    this.element.className = 'modal-backdrop';

    this.render();
    this.initGlobalKeys();

    onAuthUpdated(async () => {
      if (!this.isOpen) return;
      try {
        await this.refreshAuthState();
      } catch (err) {
        console.error('Failed to refresh settings on auth update:', err);
      }
      this.render();
    });
  }

  public getElement(): HTMLElement {
    return this.element;
  }

  private async refreshAuthState(): Promise<void> {
    this.settings = await getSettings();
    try {
      this.currentUser = await scGetMe();
      this.authError = null;
    } catch (err: unknown) {
      this.authError = formatAuthError(err);
    }
  }

  public async open(): Promise<void> {
    try {
      await this.refreshAuthState();
      this.parseProxyProtocol();
      this.render();
      this.isOpen = true;
      this.element.classList.add('open');
    } catch (err) {
      console.error('Failed to load settings:', err);
    }
  }

  public close(): void {
    this.isOpen = false;
    this.element.classList.remove('open');
  }

  private initGlobalKeys(): void {
    window.addEventListener('keydown', (e) => {
      if (this.isOpen && e.key === 'Escape') {
        this.close();
      }
    });

    this.element.addEventListener('click', (e) => {
      if (e.target === this.element) {
        this.close();
      }
    });
  }

  private parseProxyProtocol(): void {
    if (!this.settings) return;
    const url = this.settings.proxy_url.toLowerCase();
    if (url.startsWith('http://')) this.selectedProtocol = 'http';
    else if (url.startsWith('https://')) this.selectedProtocol = 'https';
    else if (url.startsWith('socks4://')) this.selectedProtocol = 'socks4';
    else this.selectedProtocol = 'socks5';
  }

  private getHostAndPort(): string {
    if (!this.settings) return '127.0.0.1:10808';
    return this.settings.proxy_url.replace(/^[a-z0-9]+:\/\//i, '');
  }

  private renderAccountSection(): string {
    if (this.currentUser && this.currentUser.username) {
      const avatarUrl = this.currentUser.avatar_url || 'https://a1.sndcdn.com/images/default_avatar_large.png';
      const username = escapeHtml(this.currentUser.username);
      const statusHtml = this.authError
        ? `<div class="settings-label-desc" style="color: #f59e0b;" title="${escapeHtml(this.authError)}">Connection / proxy issue &mdash; Retry</div>`
        : `<div class="settings-label-desc" style="color: #22c55e;">Connected to SoundCloud</div>`;
      return `
        <div class="settings-row" style="align-items: center;">
          <div style="display: flex; align-items: center; gap: 12px;">
            <img src="${avatarUrl}" style="width: 36px; height: 36px; border-radius: 50%; object-fit: cover;" alt="${username}" />
            <div>
              <div class="settings-label-title">${username}</div>
              ${statusHtml}
            </div>
          </div>
          <div style="display: flex; align-items: center; gap: 8px;">
            ${this.authError ? `<button class="btn-secondary" id="modal-btn-retry-auth" style="padding: 0 14px; height: 32px; font-size: 12px;">Retry</button>` : ''}
            <button class="btn-secondary" id="modal-btn-signout" style="padding: 0 14px; height: 32px; font-size: 12px;">Sign Out</button>
          </div>
        </div>
      `;
    }

    if (this.authError || Boolean(this.settings?.oauth_token)) {
      const safeErr = escapeHtml(
        this.authError || 'Session token is saved, but profile verification could not reach SoundCloud.'
      );
      return `
        <div class="settings-row" style="align-items: center;">
          <div style="min-width: 0; flex: 1;">
            <div class="settings-label-title">Signed in (session saved)</div>
            <div class="settings-label-desc" style="color: #f59e0b;" title="${safeErr}">
              Connection / proxy issue &mdash; Retry
            </div>
          </div>
          <div style="display: flex; align-items: center; gap: 8px; flex-shrink: 0;">
            <button class="btn-secondary" id="modal-btn-retry-auth" style="padding: 0 14px; height: 32px; font-size: 12px;">Retry</button>
            <button class="btn-secondary" id="modal-btn-signout" style="padding: 0 14px; height: 32px; font-size: 12px;">Sign Out</button>
          </div>
        </div>
      `;
    }

    return `
      <div class="token-guide-box token-guide-compact">
        <div class="token-guide-header">
          <div>
            <div class="token-guide-title">Connect with <code>oauth_token</code> <span class="token-recommended-badge">Recommended</span></div>
            <div class="settings-label-desc">Sign in via your desktop browser cookie.</div>
          </div>
          <button class="btn-secondary token-open-browser-btn" id="setting-btn-open-browser" type="button">
            ${EXTERNAL_LINK_ICON}
            <span>Open SoundCloud in Browser</span>
          </button>
        </div>

        <ol class="token-steps-list">
          <li>
            <span class="token-step-num">1</span>
            <span>Open <strong>soundcloud.com</strong> in your regular browser (Chrome, Edge, Firefox, etc.) and sign in (Google, Apple, or email).</span>
          </li>
          <li>
            <span class="token-step-num">2</span>
            <span>Press <kbd>F12</kbd> &rarr; open <strong>Application</strong> (or <strong>Storage</strong> in Firefox) &rarr; <strong>Cookies</strong> &rarr; <code>https://soundcloud.com</code>.</span>
          </li>
          <li>
            <span class="token-step-num">3</span>
            <span>Copy the value of <code>oauth_token</code>, paste it below, and click <strong>Connect</strong>.</span>
          </li>
        </ol>

        <div class="token-input-row">
          <div class="token-input-wrap">
            <input
              type="${this.tokenVisible ? 'text' : 'password'}"
              class="settings-input token-input-field"
              id="setting-oauth-token-input"
              placeholder="Paste oauth_token value..."
              autocomplete="off"
              spellcheck="false"
            />
            <button
              type="button"
              class="token-visibility-btn"
              id="setting-btn-toggle-token-vis"
              title="${this.tokenVisible ? 'Hide token' : 'Show token'}"
            >
              ${this.tokenVisible ? EYE_OFF_ICON : EYE_ICON}
            </button>
          </div>
          <button class="btn-primary token-connect-btn" id="setting-btn-connect-token" type="button">Connect</button>
        </div>

        <div id="modal-token-status" class="signin-status" style="display: none;"></div>

        <div class="signin-fallback-inline">
          <span class="settings-label-desc">SoundCloud and Google OAuth may block embedded WebView2 logins.</span>
          <button class="btn-secondary signin-fallback-btn-sm" id="modal-btn-signin" type="button">
            Try Embedded Browser Window (Experimental)
          </button>
        </div>
      </div>
    `;
  }

  private render(): void {
    if (!this.settings) return;

    this.element.innerHTML = `
      <div class="settings-modal-card">
        <div class="modal-header">
          <span class="modal-title">Settings</span>
          <button class="titlebar-btn close-btn" id="modal-btn-close">
            <svg width="12" height="12" viewBox="0 0 12 12"><path d="M2 2L10 10M10 2L2 10" stroke="currentColor" stroke-width="1.5" stroke-linecap="round"/></svg>
          </button>
        </div>

        <div class="modal-body">
          <!-- Account Section -->
          <div class="settings-group">
            <span class="settings-group-title">Account</span>
            ${this.renderAccountSection()}
          </div>

          <!-- Appearance Section -->
          <div class="settings-group">
            <span class="settings-group-title">Appearance</span>
            <div class="settings-row">
              <div>
                <div class="settings-label-title">AMOLED Deep Dark</div>
                <div class="settings-label-desc">Pure pitch-black palette with higher contrast</div>
              </div>
              <label class="toggle-switch">
                <input type="checkbox" id="setting-dark-theme" ${this.settings.dark_theme_enabled ? 'checked' : ''} />
                <span class="toggle-slider"></span>
              </label>
            </div>
          </div>

          <!-- Integrations Section -->
          <div class="settings-group">
            <span class="settings-group-title">Integrations & System</span>
            <div class="settings-row">
              <div>
                <div class="settings-label-title">Discord Rich Presence</div>
                <div class="settings-label-desc">Display active track, artist and high-res cover on Discord</div>
              </div>
              <label class="toggle-switch">
                <input type="checkbox" id="setting-discord-rpc" ${this.settings.discord_rpc_enabled ? 'checked' : ''} />
                <span class="toggle-slider"></span>
              </label>
            </div>
            <div class="settings-row">
              <div>
                <div class="settings-label-title">Minimize to System Tray</div>
                <div class="settings-label-desc">Keep audio playing in background when window is closed</div>
              </div>
              <label class="toggle-switch">
                <input type="checkbox" id="setting-minimize-tray" ${this.settings.minimize_to_tray ? 'checked' : ''} />
                <span class="toggle-slider"></span>
              </label>
            </div>
          </div>

          <!-- Proxy Section -->
          <div class="settings-group">
            <span class="settings-group-title">Network & Proxy</span>
            <div class="settings-row">
              <div>
                <div class="settings-label-title">Enable Proxy</div>
                <div class="settings-label-desc">Route all SoundCloud API and audio streams through proxy</div>
              </div>
              <label class="toggle-switch">
                <input type="checkbox" id="setting-proxy-enabled" ${this.settings.proxy_enabled ? 'checked' : ''} />
                <span class="toggle-slider"></span>
              </label>
            </div>

            <div class="protocol-pills">
              <div class="protocol-pill ${this.selectedProtocol === 'socks5' ? 'active' : ''}" data-proto="socks5">SOCKS5</div>
              <div class="protocol-pill ${this.selectedProtocol === 'http' ? 'active' : ''}" data-proto="http">HTTP</div>
              <div class="protocol-pill ${this.selectedProtocol === 'https' ? 'active' : ''}" data-proto="https">HTTPS</div>
              <div class="protocol-pill ${this.selectedProtocol === 'socks4' ? 'active' : ''}" data-proto="socks4">SOCKS4</div>
            </div>

            <div style="display: flex; gap: 8px; margin-top: 8px;">
              <input type="text" class="settings-input" id="setting-proxy-address" value="${this.getHostAndPort()}" placeholder="127.0.0.1:10808 or user:pass@host:port" style="flex: 1;" />
              <button class="btn-secondary" id="btn-test-proxy" style="white-space: nowrap; padding: 0 14px;">Test Proxy</button>
            </div>
            <div id="proxy-test-status" style="margin-top: 8px; font-size: 12px; line-height: 1.5; color: var(--color-text-secondary); display: none;"></div>
          </div>

          <!-- Updates Section -->
          <div class="settings-group">
            <span class="settings-group-title">Software Updates</span>
            <div class="settings-row">
              <div>
                <div class="settings-label-title">SoundCloud Desktop Client</div>
                <div class="settings-label-desc" id="setting-update-status">Checking for updates...</div>
              </div>
              <button class="btn-secondary" id="btn-check-updates">Check Now</button>
            </div>
          </div>
        </div>

        <div class="modal-footer">
          <button class="btn-secondary" id="modal-btn-cancel">Close</button>
          <button class="btn-primary" id="modal-btn-save">Save</button>
        </div>
      </div>
    `;

    this.bindEvents();
    this.runUpdateCheck();
  }

  private bindEvents(): void {
    const closeBtn = this.element.querySelector('#modal-btn-close');
    const cancelBtn = this.element.querySelector('#modal-btn-cancel');
    const saveBtn = this.element.querySelector<HTMLButtonElement>('#modal-btn-save');

    closeBtn?.addEventListener('click', () => this.close());
    cancelBtn?.addEventListener('click', () => this.close());

    const openBrowserBtn = this.element.querySelector('#setting-btn-open-browser');
    openBrowserBtn?.addEventListener('click', async () => {
      try {
        await openExternalUrl(SOUNDCLOUD_HOME_URL);
      } catch (err: unknown) {
        const opened = window.open(SOUNDCLOUD_HOME_URL, '_blank', 'noopener,noreferrer');
        if (!opened && tokenStatus) {
          tokenStatus.style.display = 'block';
          tokenStatus.className = 'signin-status signin-status-error';
          tokenStatus.textContent = `Could not open browser: ${err instanceof Error ? err.message : String(err)}`;
        }
      }
    });

    const signInBtn = this.element.querySelector('#modal-btn-signin');
    signInBtn?.addEventListener('click', async () => {
      try {
        await scLogin();
      } catch (err: unknown) {
        if (tokenStatus) {
          tokenStatus.style.display = 'block';
          tokenStatus.className = 'signin-status signin-status-error';
          tokenStatus.textContent = err instanceof Error ? err.message : String(err);
        }
      }
    });

    const retryAuthBtn = this.element.querySelector<HTMLButtonElement>('#modal-btn-retry-auth');
    retryAuthBtn?.addEventListener('click', async () => {
      retryAuthBtn.disabled = true;
      retryAuthBtn.textContent = 'Checking...';
      try {
        await this.refreshAuthState();
      } catch (err) {
        console.error('Failed to retry auth check:', err);
      }
      this.render();
      if (!this.authError && this.settings) {
        this.onSettingsUpdated(this.settings);
      }
    });

    const signOutBtn = this.element.querySelector('#modal-btn-signout');
    signOutBtn?.addEventListener('click', async () => {
      await scLogout();
      LikesStore.getInstance().clear();
      this.currentUser = null;
      this.authError = null;
      this.settings = await getSettings();
      this.render();
      this.onSettingsUpdated(this.settings);
    });

    const connectTokenBtn = this.element.querySelector<HTMLButtonElement>('#setting-btn-connect-token');
    const tokenInput = this.element.querySelector<HTMLInputElement>('#setting-oauth-token-input');
    const toggleVisBtn = this.element.querySelector<HTMLButtonElement>('#setting-btn-toggle-token-vis');
    const tokenStatus = this.element.querySelector<HTMLElement>('#modal-token-status');

    toggleVisBtn?.addEventListener('click', () => {
      this.tokenVisible = !this.tokenVisible;
      if (tokenInput) {
        tokenInput.type = this.tokenVisible ? 'text' : 'password';
      }
      toggleVisBtn.title = this.tokenVisible ? 'Hide token' : 'Show token';
      toggleVisBtn.innerHTML = this.tokenVisible ? EYE_OFF_ICON : EYE_ICON;
    });

    const connectToken = async (): Promise<void> => {
      const rawToken = tokenInput?.value.trim() || '';
      if (!rawToken) {
        if (tokenStatus) {
          tokenStatus.style.display = 'block';
          tokenStatus.className = 'signin-status signin-status-error';
          tokenStatus.textContent = 'Please enter an oauth_token.';
        }
        return;
      }

      if (tokenStatus) {
        tokenStatus.style.display = 'block';
        tokenStatus.className = 'signin-status signin-status-info';
        tokenStatus.textContent = 'Validating token with SoundCloud...';
      }
      if (connectTokenBtn) {
        connectTokenBtn.disabled = true;
        connectTokenBtn.textContent = 'Connecting...';
      }

      try {
        const user = await scLoginWithToken(rawToken);
        this.currentUser = user;
        this.authError = null;
        this.tokenVisible = false;
        this.settings = await getSettings();
        showToast(`Signed in as ${user.username || 'SoundCloud'}`);
        this.render();
        this.onSettingsUpdated(this.settings);
      } catch (err: unknown) {
        if (tokenStatus) {
          tokenStatus.style.display = 'block';
          tokenStatus.className = 'signin-status signin-status-error';
          tokenStatus.textContent = err instanceof Error ? err.message : String(err);
        }
        if (connectTokenBtn) {
          connectTokenBtn.disabled = false;
          connectTokenBtn.textContent = 'Connect';
        }
      }
    };

    connectTokenBtn?.addEventListener('click', () => {
      void connectToken();
    });

    tokenInput?.addEventListener('keydown', (e: KeyboardEvent) => {
      if (e.key === 'Enter') {
        e.preventDefault();
        void connectToken();
      }
    });

    const darkToggle = this.element.querySelector<HTMLInputElement>('#setting-dark-theme');
    darkToggle?.addEventListener('change', async () => {
      if (!this.settings) return;
      this.settings.dark_theme_enabled = darkToggle.checked;
      if (this.settings.dark_theme_enabled) {
        document.documentElement.classList.add('sc-dark-theme');
      } else {
        document.documentElement.classList.remove('sc-dark-theme');
      }
      this.settings = await saveSettings(this.settings);
      this.onSettingsUpdated(this.settings);
    });

    const discordToggle = this.element.querySelector<HTMLInputElement>('#setting-discord-rpc');
    discordToggle?.addEventListener('change', async () => {
      if (!this.settings) return;
      this.settings.discord_rpc_enabled = discordToggle.checked;
      this.settings = await saveSettings(this.settings);
      this.onSettingsUpdated(this.settings);
    });

    const trayToggle = this.element.querySelector<HTMLInputElement>('#setting-minimize-tray');
    trayToggle?.addEventListener('change', async () => {
      if (!this.settings) return;
      this.settings.minimize_to_tray = trayToggle.checked;
      this.settings = await saveSettings(this.settings);
      this.onSettingsUpdated(this.settings);
    });

    const pills = this.element.querySelectorAll<HTMLElement>('.protocol-pill');
    pills.forEach((pill) => {
      pill.addEventListener('click', () => {
        pills.forEach(p => p.classList.remove('active'));
        pill.classList.add('active');
        this.selectedProtocol = pill.getAttribute('data-proto') || 'socks5';
      });
    });

    const testProxyBtn = this.element.querySelector<HTMLButtonElement>('#btn-test-proxy');
    const proxyStatusEl = this.element.querySelector<HTMLElement>('#proxy-test-status');

    testProxyBtn?.addEventListener('click', async () => {
      const addressInput = this.element.querySelector<HTMLInputElement>('#setting-proxy-address');
      const raw = addressInput?.value.trim() || '';
      if (!raw) {
        if (proxyStatusEl) {
          proxyStatusEl.style.display = 'block';
          proxyStatusEl.style.color = '#ef4444';
          proxyStatusEl.textContent = 'Proxy address cannot be empty.';
        }
        return;
      }

      if (raw.includes('@')) {
        const creds = raw.split('@')[0].replace(/^[a-z0-9]+:\/\//i, '');
        if (!creds.includes(':')) {
          if (proxyStatusEl) {
            proxyStatusEl.style.display = 'block';
            proxyStatusEl.style.color = '#ef4444';
            proxyStatusEl.innerHTML = '<strong>Format Error:</strong> Missing colon \':\' between username and password.<br>Expected: <code>username:password@host:port</code>';
          }
          return;
        }
      }

      const clean = raw.replace(/^[a-z0-9]+:\/\//i, '');
      const fullUrl = `${this.selectedProtocol}://${clean}`;

      if (proxyStatusEl) {
        proxyStatusEl.style.display = 'block';
        proxyStatusEl.style.color = 'var(--color-text-secondary)';
        proxyStatusEl.innerHTML = '<span style="color:#60a5fa;">Testing proxy connection... (Step 1: IP check -> Step 2: Stream resolve -> Step 3: Media fetch)</span>';
      }
      if (testProxyBtn) testProxyBtn.disabled = true;

      try {
        const res = await testProxy(fullUrl);
        if (proxyStatusEl) {
          if (res.success) {
            proxyStatusEl.style.color = '#22c55e';
            proxyStatusEl.innerHTML = `
              <div style="font-weight: 600; margin-bottom: 4px;">Proxy Verified Successfully!</div>
              <div>Direct IP: ${res.direct_ip || 'N/A'} | Exit IP: <strong>${res.exit_ip}</strong> (${res.country})</div>
              <div>Step 1 (IP & Country): ${res.step1_ip_status}</div>
              <div>Step 2 (Stream Resolution): ${res.step2_resolve_status}</div>
              <div>Step 3 (Media Fetch): ${res.step3_media_status}</div>
            `;
          } else {
            proxyStatusEl.style.color = '#ef4444';
            proxyStatusEl.innerHTML = `
              <div style="font-weight: 600; margin-bottom: 4px;">Proxy Test Failed:</div>
              <div>Direct IP: ${res.direct_ip || 'N/A'} | Exit IP: ${res.exit_ip || 'N/A'}</div>
              <div>Step 1: ${res.step1_ip_status}</div>
              <div>Step 2: ${res.step2_resolve_status}</div>
              <div>Step 3: ${res.step3_media_status}</div>
              ${res.error ? `<div style="margin-top: 4px; color: #f87171;"><strong>Error:</strong> ${res.error}</div>` : ''}
            `;
          }
        }
      } catch (err: unknown) {
        if (proxyStatusEl) {
          proxyStatusEl.style.color = '#ef4444';
          const msg = err instanceof Error ? err.message : String(err);
          proxyStatusEl.textContent = `Proxy test command error: ${msg}`;
        }
      } finally {
        if (testProxyBtn) testProxyBtn.disabled = false;
      }
    });

    const checkBtn = this.element.querySelector('#btn-check-updates');
    checkBtn?.addEventListener('click', () => this.runUpdateCheck(true));

    saveBtn?.addEventListener('click', async () => {
      if (!this.settings) return;
      const proxyEnabled = this.element.querySelector<HTMLInputElement>('#setting-proxy-enabled')?.checked || false;
      const proxyAddress = this.element.querySelector<HTMLInputElement>('#setting-proxy-address')?.value.trim() || '127.0.0.1:10808';

      if (proxyEnabled && proxyAddress.includes('@')) {
        const creds = proxyAddress.split('@')[0].replace(/^[a-z0-9]+:\/\//i, '');
        if (!creds.includes(':')) {
          if (proxyStatusEl) {
            proxyStatusEl.style.display = 'block';
            proxyStatusEl.style.color = '#ef4444';
            proxyStatusEl.innerHTML = '<strong>Save Blocked:</strong> Missing colon \':\' in proxy credentials.<br>Format must be: <code>username:password@host:port</code>';
          }
          return;
        }
      }

      this.settings.proxy_enabled = proxyEnabled;
      this.settings.proxy_url = `${this.selectedProtocol}://${proxyAddress.replace(/^[a-z0-9]+:\/\//i, '')}`;

      try {
        if (saveBtn) {
          saveBtn.disabled = true;
          saveBtn.textContent = 'Saving...';
        }
        this.settings = await saveSettings(this.settings);
        const shouldRecheckAuth = Boolean(this.authError) || (Boolean(this.settings.oauth_token) && !this.currentUser);
        if (shouldRecheckAuth) {
          await this.refreshAuthState();
          this.render();
        }
        this.onSettingsUpdated(this.settings);
        const liveStatusEl = this.element.querySelector<HTMLElement>('#proxy-test-status');
        if (liveStatusEl) {
          liveStatusEl.style.display = 'block';
          liveStatusEl.style.color = '#22c55e';
          liveStatusEl.textContent = 'Settings saved and applied successfully.';
        }
        const liveSaveBtn = this.element.querySelector<HTMLButtonElement>('#modal-btn-save');
        if (liveSaveBtn) {
          liveSaveBtn.textContent = 'Saved!';
          setTimeout(() => {
            const btn = this.element.querySelector<HTMLButtonElement>('#modal-btn-save');
            if (btn) {
              btn.disabled = false;
              btn.textContent = 'Save';
            }
          }, 1500);
        }
      } catch (e: unknown) {
        if (saveBtn) {
          saveBtn.disabled = false;
          saveBtn.textContent = 'Save';
        }
        if (proxyStatusEl) {
          proxyStatusEl.style.display = 'block';
          proxyStatusEl.style.color = '#ef4444';
          const msg = e instanceof Error ? e.message : String(e);
          proxyStatusEl.textContent = `Save error: ${msg}`;
        }
      }
    });
  }

  private async runUpdateCheck(manual: boolean = false): Promise<void> {
    const statusEl = this.element.querySelector('#setting-update-status');
    const checkBtn = this.element.querySelector<HTMLButtonElement>('#btn-check-updates');
    if (manual && statusEl) statusEl.textContent = 'Checking for updates...';

    try {
      const res: UpdateCheckResponse = await checkUpdate();
      if (!statusEl) return;

      if (res.available && res.version) {
        statusEl.textContent = `New version v${res.version} is available!`;
        if (checkBtn) {
          checkBtn.textContent = 'Install & Restart';
          checkBtn.onclick = async () => {
            statusEl.textContent = 'Downloading update...';
            checkBtn.disabled = true;
            await installUpdate();
          };
        }
      } else {
        statusEl.textContent = `You are on the latest version (v${res.current_version}).`;
      }
    } catch (e) {
      if (statusEl) statusEl.textContent = `Update check failed.`;
    }
  }
}
