import { openExternalUrl, onAuthUpdated, scLogin, scLoginWithToken } from '../ipc.ts';
import { showToast } from './Toast.ts';

const SOUNDCLOUD_HOME_URL = 'https://soundcloud.com';

const EYE_ICON = `<svg width="15" height="15" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"><path d="M1 12s4-8 11-8 11 8 11 8-4 8-11 8-11-8-11-8z"></path><circle cx="12" cy="12" r="3"></circle></svg>`;
const EYE_OFF_ICON = `<svg width="15" height="15" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"><path d="M17.94 17.94A10.07 10.07 0 0 1 12 20c-7 0-11-8-11-8a18.45 18.45 0 0 1 5.06-5.94M9.9 4.24A9.12 9.12 0 0 1 12 4c7 0 11 8 11 8a18.5 18.5 0 0 1-2.16 3.19m-6.72-1.07a3 3 0 1 1-4.24-4.24"></path><line x1="1" y1="1" x2="23" y2="23"></line></svg>`;
const EXTERNAL_LINK_ICON = `<svg width="14" height="14" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"><path d="M18 13v6a2 2 0 0 1-2 2H5a2 2 0 0 1-2-2V8a2 2 0 0 1 2-2h6"></path><polyline points="15 3 21 3 21 9"></polyline><line x1="10" y1="14" x2="21" y2="3"></line></svg>`;

export class SignInModal {
  private element: HTMLElement;
  private isOpen: boolean = false;
  private isConnecting: boolean = false;
  private tokenVisible: boolean = false;

  constructor() {
    this.element = document.createElement('div');
    this.element.className = 'modal-backdrop';
    this.element.id = 'signin-modal-backdrop';

    this.render();
    this.initGlobalListeners();
  }

  public getElement(): HTMLElement {
    return this.element;
  }

  public open(): void {
    this.isOpen = true;
    this.isConnecting = false;
    this.tokenVisible = false;
    this.render();
    this.element.classList.add('open');
    requestAnimationFrame(() => {
      this.element.querySelector<HTMLInputElement>('#signin-oauth-token-input')?.focus();
    });
  }

  public close(): void {
    this.isOpen = false;
    this.element.classList.remove('open');
  }

  private initGlobalListeners(): void {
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

    onAuthUpdated((token) => {
      if (this.isOpen && token) {
        this.close();
      }
    });
  }

  private setStatus(message: string, tone: 'info' | 'error' | 'success'): void {
    const statusEl = this.element.querySelector<HTMLElement>('#signin-token-status');
    if (!statusEl) return;
    statusEl.style.display = 'block';
    statusEl.className = `signin-status signin-status-${tone}`;
    statusEl.textContent = message;
  }

  private render(): void {
    this.element.innerHTML = `
      <div class="settings-modal-card signin-modal-card">
        <div class="modal-header">
          <div style="display: flex; align-items: center; gap: 10px;">
            <svg width="20" height="20" viewBox="0 0 24 24" fill="var(--accent)" style="flex-shrink: 0;">
              <path d="M23.999 14.165c-.052 1.796-1.612 3.169-3.4 3.169h-8.18a.68.68 0 0 1-.675-.683V7.862a.747.747 0 0 1 .452-.724s.75-.513 2.333-.513a5.364 5.364 0 0 1 2.763.755 5.433 5.433 0 0 1 2.57 3.54c.282-.08.574-.121.868-.12.884 0 1.73.358 2.347.992s.948 1.49.922 2.373ZM10.721 8.421c.247 2.98.427 5.697 0 8.672a.264.264 0 0 1-.53 0c-.395-2.946-.22-5.718 0-8.672a.264.264 0 0 1 .53 0ZM9.072 9.448c.285 2.659.37 4.986-.006 7.655a.277.277 0 0 1-.55 0c-.331-2.63-.256-5.02 0-7.655a.277.277 0 0 1 .556 0Zm-1.663-.257c.27 2.726.39 5.171 0 7.904a.266.266 0 0 1-.532 0c-.38-2.69-.257-5.21 0-7.904a.266.266 0 0 1 .532 0Zm-1.647.77a26.108 26.108 0 0 1-.008 7.147.272.272 0 0 1-.542 0 27.955 27.955 0 0 1 0-7.147.275.275 0 0 1 .55 0Zm-1.67 1.769c.421 1.865.228 3.5-.029 5.388a.257.257 0 0 1-.514 0c-.21-1.858-.398-3.549 0-5.389a.272.272 0 0 1 .543 0Zm-1.655-.273c.388 1.897.26 3.508-.01 5.412-.026.28-.514.283-.54 0-.244-1.878-.347-3.54-.01-5.412a.283.283 0 0 1 .56 0Zm-1.668.911c.4 1.268.257 2.292-.026 3.572a.257.257 0 0 1-.514 0c-.241-1.262-.354-2.312-.023-3.572a.283.283 0 0 1 .563 0Z"/>
            </svg>
            <span class="modal-title">Sign in to SoundCloud</span>
          </div>
          <button class="titlebar-btn close-btn" id="signin-btn-close" title="Close">
            <svg width="12" height="12" viewBox="0 0 12 12"><path d="M2 2L10 10M10 2L2 10" stroke="currentColor" stroke-width="1.5" stroke-linecap="round"/></svg>
          </button>
        </div>

        <div class="modal-body" style="gap: 16px;">
          <div class="token-guide-box">
            <div class="token-guide-header">
              <div>
                <div class="token-guide-title">Connect with <code>oauth_token</code> <span class="token-recommended-badge">Recommended</span></div>
                <div class="settings-label-desc">Fast, reliable sign-in using your regular desktop browser session.</div>
              </div>
              <button class="btn-secondary token-open-browser-btn" id="signin-btn-open-browser" type="button">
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
                  id="signin-oauth-token-input"
                  placeholder="Paste oauth_token value..."
                  autocomplete="off"
                  spellcheck="false"
                />
                <button
                  type="button"
                  class="token-visibility-btn"
                  id="signin-btn-toggle-visibility"
                  title="${this.tokenVisible ? 'Hide token' : 'Show token'}"
                >
                  ${this.tokenVisible ? EYE_OFF_ICON : EYE_ICON}
                </button>
              </div>
              <button class="btn-primary token-connect-btn" id="signin-btn-connect" type="button">Connect</button>
            </div>

            <div id="signin-token-status" class="signin-status" style="display: none;"></div>
          </div>

          <div class="signin-divider"><span>or</span></div>

          <div class="signin-fallback-box">
            <div class="signin-fallback-text">
              <div class="signin-fallback-title">Embedded Browser Window</div>
              <div class="settings-label-desc">SoundCloud and Google OAuth frequently block embedded WebView2 login windows. Use only if you want to try it anyway.</div>
            </div>
            <button class="btn-secondary signin-fallback-btn" id="signin-btn-webview" type="button">
              Try Embedded Browser Window (Experimental)
            </button>
          </div>
        </div>
      </div>
    `;

    this.bindEvents();
  }

  private bindEvents(): void {
    this.element.querySelector('#signin-btn-close')?.addEventListener('click', () => this.close());

    this.element.querySelector('#signin-btn-open-browser')?.addEventListener('click', async () => {
      try {
        await openExternalUrl(SOUNDCLOUD_HOME_URL);
      } catch (err: unknown) {
        const opened = window.open(SOUNDCLOUD_HOME_URL, '_blank', 'noopener,noreferrer');
        if (!opened) {
          this.setStatus(
            `Could not open browser automatically: ${err instanceof Error ? err.message : String(err)}`,
            'error'
          );
        }
      }
    });

    const tokenInput = this.element.querySelector<HTMLInputElement>('#signin-oauth-token-input');
    const toggleVisBtn = this.element.querySelector<HTMLButtonElement>('#signin-btn-toggle-visibility');
    const connectBtn = this.element.querySelector<HTMLButtonElement>('#signin-btn-connect');

    toggleVisBtn?.addEventListener('click', () => {
      this.tokenVisible = !this.tokenVisible;
      if (tokenInput) {
        tokenInput.type = this.tokenVisible ? 'text' : 'password';
      }
      toggleVisBtn.title = this.tokenVisible ? 'Hide token' : 'Show token';
      toggleVisBtn.innerHTML = this.tokenVisible ? EYE_OFF_ICON : EYE_ICON;
    });

    const submitToken = async (): Promise<void> => {
      if (this.isConnecting) return;
      const rawToken = tokenInput?.value.trim() || '';
      if (!rawToken) {
        this.setStatus('Please paste your oauth_token cookie value first.', 'error');
        tokenInput?.focus();
        return;
      }

      this.isConnecting = true;
      if (connectBtn) {
        connectBtn.disabled = true;
        connectBtn.textContent = 'Connecting...';
      }
      this.setStatus('Validating token with SoundCloud...', 'info');

      try {
        const user = await scLoginWithToken(rawToken);
        const username = user.username || 'SoundCloud';
        if (tokenInput) tokenInput.value = '';
        this.setStatus(`Connected as ${username}`, 'success');
        showToast(`Signed in as ${username}`);
        this.close();
      } catch (err: unknown) {
        const msg = err instanceof Error ? err.message : String(err);
        this.setStatus(msg, 'error');
      } finally {
        this.isConnecting = false;
        if (connectBtn) {
          connectBtn.disabled = false;
          connectBtn.textContent = 'Connect';
        }
      }
    };

    connectBtn?.addEventListener('click', () => {
      void submitToken();
    });

    tokenInput?.addEventListener('keydown', (e: KeyboardEvent) => {
      if (e.key === 'Enter') {
        e.preventDefault();
        void submitToken();
      }
    });

    const webviewBtn = this.element.querySelector<HTMLButtonElement>('#signin-btn-webview');
    webviewBtn?.addEventListener('click', async () => {
      try {
        await scLogin();
      } catch (err: unknown) {
        const msg = err instanceof Error ? err.message : String(err);
        this.setStatus(`Embedded login window error: ${msg}`, 'error');
      }
    });
  }
}
