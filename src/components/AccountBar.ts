import { scLogout, scGetMe, formatAuthError } from '../ipc.ts';
import { AppNavigator } from '../state/AppNavigator.ts';
import { LikesStore } from '../state/LikesStore.ts';
import type { User, ViewType } from '../types.ts';

function escapeHtml(text: string): string {
  return text
    .replace(/&/g, '&amp;')
    .replace(/</g, '&lt;')
    .replace(/>/g, '&gt;')
    .replace(/"/g, '&quot;')
    .replace(/'/g, '&#39;');
}

export class AccountBar {
  private element: HTMLElement;
  private currentUser: User | null = null;
  private connectionError: string | null = null;
  private hasSavedSession: boolean = false;
  private menuOpen: boolean = false;
  private onUserChanged?: (user: User | null) => void;
  private onNavigate?: (view: ViewType) => void;
  private onOpenSignIn?: () => void;

  constructor(
    onUserChanged?: (user: User | null) => void,
    onNavigate?: (view: ViewType) => void,
    onOpenSignIn?: () => void
  ) {
    this.onUserChanged = onUserChanged;
    this.onNavigate = onNavigate;
    this.onOpenSignIn = onOpenSignIn;
    this.element = document.createElement('div');
    this.element.className = 'header-account-bar';
    this.element.setAttribute('data-tauri-drag-region', 'false');
    this.element.style.setProperty('-webkit-app-region', 'no-drag');

    this.render();
    void this.refreshUser(false);

    document.addEventListener('click', (e) => {
      if (!this.element.contains(e.target as Node)) {
        this.closeMenu();
      }
    });
  }

  public getElement(): HTMLElement {
    return this.element;
  }

  public hasConnectionError(): boolean {
    return this.connectionError !== null;
  }

  public async refreshUser(notify: boolean = true): Promise<User | null> {
    const previousUserId = this.currentUser?.id ?? null;
    const hadError = this.connectionError !== null;

    try {
      const user = await scGetMe();
      this.connectionError = null;
      this.currentUser = user;
      this.hasSavedSession = user !== null;
      this.render();

      const currentUserId = user?.id ?? null;
      if (notify && this.onUserChanged && (previousUserId !== currentUserId || hadError)) {
        this.onUserChanged(this.currentUser);
      }
    } catch (err: unknown) {
      this.hasSavedSession = true;
      this.connectionError = formatAuthError(err);
      this.render();
    }

    return this.currentUser;
  }

  private closeMenu(): void {
    this.menuOpen = false;
    const menu = this.element.querySelector('.account-menu');
    menu?.classList.remove('open');
  }

  private toggleMenu(): void {
    this.menuOpen = !this.menuOpen;
    const menu = this.element.querySelector('.account-menu');
    if (this.menuOpen) {
      menu?.classList.add('open');
    } else {
      menu?.classList.remove('open');
    }
  }

  private render(): void {
    if (!this.currentUser) {
      if (this.hasSavedSession && this.connectionError) {
        const safeErr = escapeHtml(this.connectionError);
        this.element.innerHTML = `
          <button class="account-retry-btn" id="account-btn-retry" data-tauri-drag-region="false" title="${safeErr}">
            <span class="account-warning-dot"></span>
            <span>Connection / proxy issue &mdash; Retry</span>
          </button>
        `;
        this.element.querySelector('#account-btn-retry')?.addEventListener('click', () => {
          void this.refreshUser(true);
        });
        return;
      }

      this.element.innerHTML = `
        <button class="account-signin-btn" id="account-btn-signin" data-tauri-drag-region="false">
          <svg width="16" height="16" viewBox="0 0 24 24" fill="#ffffff" style="flex-shrink: 0;">
            <path d="M23.999 14.165c-.052 1.796-1.612 3.169-3.4 3.169h-8.18a.68.68 0 0 1-.675-.683V7.862a.747.747 0 0 1 .452-.724s.75-.513 2.333-.513a5.364 5.364 0 0 1 2.763.755 5.433 5.433 0 0 1 2.57 3.54c.282-.08.574-.121.868-.12.884 0 1.73.358 2.347.992s.948 1.49.922 2.373ZM10.721 8.421c.247 2.98.427 5.697 0 8.672a.264.264 0 0 1-.53 0c-.395-2.946-.22-5.718 0-8.672a.264.264 0 0 1 .53 0ZM9.072 9.448c.285 2.659.37 4.986-.006 7.655a.277.277 0 0 1-.55 0c-.331-2.63-.256-5.02 0-7.655a.277.277 0 0 1 .556 0Zm-1.663-.257c.27 2.726.39 5.171 0 7.904a.266.266 0 0 1-.532 0c-.38-2.69-.257-5.21 0-7.904a.266.266 0 0 1 .532 0Zm-1.647.77a26.108 26.108 0 0 1-.008 7.147.272.272 0 0 1-.542 0 27.955 27.955 0 0 1 0-7.147.275.275 0 0 1 .55 0Zm-1.67 1.769c.421 1.865.228 3.5-.029 5.388a.257.257 0 0 1-.514 0c-.21-1.858-.398-3.549 0-5.389a.272.272 0 0 1 .543 0Zm-1.655-.273c.388 1.897.26 3.508-.01 5.412-.026.28-.514.283-.54 0-.244-1.878-.347-3.54-.01-5.412a.283.283 0 0 1 .56 0Zm-1.668.911c.4 1.268.257 2.292-.026 3.572a.257.257 0 0 1-.514 0c-.241-1.262-.354-2.312-.023-3.572a.283.283 0 0 1 .563 0Z"/>
          </svg>
          <span>Sign In</span>
        </button>
      `;
      this.element.querySelector('#account-btn-signin')?.addEventListener('click', () => {
        if (this.onOpenSignIn) {
          this.onOpenSignIn();
        } else {
          AppNavigator.openSignIn();
        }
      });
      return;
    }

    const avatarUrl = this.currentUser.avatar_url || 'https://a1.sndcdn.com/images/default_avatar_large.png';
    const username = escapeHtml(this.currentUser.username || 'User');
    const safeErr = this.connectionError ? escapeHtml(this.connectionError) : '';

    this.element.innerHTML = `
      <div class="account-avatar-btn ${this.connectionError ? 'has-warning' : ''}" id="account-avatar-toggle" title="${this.connectionError ? `${username} — ${safeErr}` : username}">
        <img src="${avatarUrl}" alt="${username}" />
        ${this.connectionError ? '<span class="account-warning-dot"></span>' : ''}
      </div>
      <div class="account-menu">
        <div class="account-menu-header">
          <div class="account-user-name">${username}</div>
        </div>
        ${this.connectionError ? `<div class="account-menu-item account-menu-retry" id="account-menu-retry" title="${safeErr}">Connection / proxy issue &mdash; Retry</div>` : ''}
        <div class="account-menu-item" id="account-menu-profile">View Profile</div>
        <div class="account-menu-item" id="account-menu-signout">Sign Out</div>
      </div>
    `;

    this.element.querySelector('#account-avatar-toggle')?.addEventListener('click', (e) => {
      e.stopPropagation();
      this.toggleMenu();
    });

    this.element.querySelector('#account-menu-retry')?.addEventListener('click', () => {
      this.closeMenu();
      void this.refreshUser(true);
    });

    this.element.querySelector('#account-menu-profile')?.addEventListener('click', () => {
      this.closeMenu();
      if (this.onNavigate) {
        this.onNavigate('profile');
      }
    });

    this.element.querySelector('#account-menu-signout')?.addEventListener('click', async () => {
      this.closeMenu();
      await scLogout();
      this.currentUser = null;
      this.hasSavedSession = false;
      this.connectionError = null;
      LikesStore.getInstance().clear();
      this.render();
    });
  }
}
