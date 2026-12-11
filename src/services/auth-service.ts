/**
 * POLARIS AUTHENTICATION SERVICE & BACKEND INTEGRATION
 * Provides session lifecycle management, active membership selection,
 * real STT-BE API authentication & session restore, plus explicit demo switcher mode.
 */

import { User, AuthSession, OrganizationMembership, Role } from '../types/auth';
import { Organization } from '../types/organization';
import { DEMO_USERS, DEFAULT_DEMO_USER_ID } from '../data/demo-data';
import { apiClient, ApiError, BackendMembershipDto, BackendRole, LoginResponse } from './api-client';

type AuthStateListener = (session: AuthSession | null) => void;

function mapBackendRoleToFrontendRole(r: BackendRole): Role {
  switch (r) {
    case 'org_admin':
      return 'school_admin';
    case 'instructor':
      return 'teacher';
    case 'learner':
      return 'student';
    case 'guardian':
      return 'parent';
    case 'platform_operator':
      return 'school_admin';
    default:
      return 'student';
  }
}

class AuthService {
  private currentSession: AuthSession | null = null;
  private listeners: Set<AuthStateListener> = new Set();
  private restorePromise: Promise<AuthSession | null> | null = null;

  private readonly STORAGE_KEY_USER = 'polaris_demo_user_id';
  private readonly STORAGE_KEY_MEMBERSHIP = 'polaris_active_membership_id';
  private readonly STORAGE_KEY_MODE = 'polaris_session_mode';
  private readonly STORAGE_KEY_BACKEND_SNAPSHOT = 'polaris_backend_session_snapshot';

  constructor() {
    apiClient.setSessionExpiredHandler(() => {
      if (this.currentSession && !this.currentSession.isDemoSession) {
        this.clearBackendStorage();
        this.currentSession = null;
        this.notifyListeners();
      }
    });
    this.initializeSession();
  }

  private isBrowser(): boolean {
    return typeof window !== 'undefined';
  }

  private getSessionStore(): Storage | null {
    try {
      return typeof sessionStorage !== 'undefined' ? sessionStorage : null;
    } catch {
      return null;
    }
  }

  private saveBackendSnapshot(session: AuthSession): void {
    if (!this.isBrowser()) return;
    const ss = this.getSessionStore();
    try {
      ss?.setItem(this.STORAGE_KEY_MODE, 'backend');
      ss?.setItem(this.STORAGE_KEY_BACKEND_SNAPSHOT, JSON.stringify(session));
      localStorage.setItem(this.STORAGE_KEY_MODE, 'backend');
      localStorage.setItem(this.STORAGE_KEY_MEMBERSHIP, session.activeMembershipId);
    } catch {
      // Ignore storage errors
    }
  }

  private clearBackendStorage(): void {
    if (!this.isBrowser()) return;
    const ss = this.getSessionStore();
    try {
      ss?.removeItem(this.STORAGE_KEY_MODE);
      ss?.removeItem(this.STORAGE_KEY_BACKEND_SNAPSHOT);
      localStorage.removeItem(this.STORAGE_KEY_MODE);
      localStorage.removeItem(this.STORAGE_KEY_USER);
      localStorage.removeItem(this.STORAGE_KEY_MEMBERSHIP);
    } catch {
      // Ignore storage errors
    }
  }

  private async buildSessionFromLoginResponse(
    res: LoginResponse,
    identifier?: string,
  ): Promise<AuthSession> {
    const orgDetails = new Map<string, Organization>();
    await Promise.all(
      res.memberships.map(async (m: BackendMembershipDto) => {
        if (orgDetails.has(m.organization_id)) return;
        try {
          const org = await apiClient.getOrganization(m.organization_id);
          orgDetails.set(m.organization_id, {
            id: org.id,
            name: org.name,
            type: 'secondary_school',
            code: org.id.slice(0, 8).toUpperCase(),
          });
        } catch {
          orgDetails.set(m.organization_id, {
            id: m.organization_id,
            name: 'سازمان آموزشی سپهر',
            type: 'secondary_school',
            code: m.organization_id.slice(0, 8).toUpperCase(),
          });
        }
      }),
    );

    const memberships: OrganizationMembership[] = res.memberships.map((m, idx) => ({
      id: m.id,
      userId: m.user_id,
      organizationId: m.organization_id,
      organization: orgDetails.get(m.organization_id) || {
        id: m.organization_id,
        name: 'سازمان آموزشی سپهر',
        type: 'secondary_school',
        code: m.organization_id.slice(0, 8).toUpperCase(),
      },
      role: mapBackendRoleToFrontendRole(m.role),
      backendRole: m.role,
      ...(m.role === 'platform_operator' ? { title: 'اپراتور پلتفرم' } : {}),
      status: m.status === 'active' ? 'active' : 'inactive',
      isPrimary: idx === 0,
    }));

    const user: User = {
      id: res.user.id,
      name: res.user.display_name,
      email: identifier || `${res.user.id.slice(0, 8)}@sepehr.ir`,
      memberships,
    };

    let storedMemId: string | null = null;
    try {
      storedMemId = localStorage.getItem(this.STORAGE_KEY_MEMBERSHIP);
    } catch {
      storedMemId = null;
    }

    const activeMembership =
      memberships.find((m) => m.id === storedMemId && m.status === 'active') ||
      memberships.find((m) => m.status === 'active') ||
      memberships[0];

    return {
      user,
      activeMembershipId: activeMembership ? activeMembership.id : '',
      isDemoSession: false,
    };
  }

  /**
   * Initializes session from persisted backend snapshot (verified async via /api/v1/me)
   * or falls back to explicit demo state in dev when no backend session is active.
   */
  private initializeSession(): void {
    const isDev = import.meta.env.DEV;
    const ss = this.getSessionStore();
    let mode: string | null = null;
    let snapshotRaw: string | null = null;

    try {
      mode = ss?.getItem(this.STORAGE_KEY_MODE) || localStorage.getItem(this.STORAGE_KEY_MODE);
      snapshotRaw = ss?.getItem(this.STORAGE_KEY_BACKEND_SNAPSHOT) || null;
    } catch {
      // Ignore SSR/storage restrictions
    }

    if (mode === 'backend') {
      if (snapshotRaw) {
        try {
          const parsed = JSON.parse(snapshotRaw) as AuthSession;
          if (parsed && parsed.user) {
            this.currentSession = { ...parsed, isDemoSession: false };
          }
        } catch {
          // Corrupt snapshot
        }
      }
      void this.restoreBackendSession();
      return;
    }

    const storedUserId = localStorage.getItem(this.STORAGE_KEY_USER) || DEFAULT_DEMO_USER_ID;
    const storedMembershipId = localStorage.getItem(this.STORAGE_KEY_MEMBERSHIP);
    const user = DEMO_USERS.find((u) => u.id === storedUserId) || DEMO_USERS[0];

    if (user && user.memberships.length > 0) {
      const activeMembership =
        user.memberships.find((m) => m.id === storedMembershipId) ||
        user.memberships.find((m) => m.isPrimary) ||
        user.memberships[0]!;

      this.currentSession = {
        user,
        activeMembershipId: activeMembership.id,
        isDemoSession: true,
      };
    } else if (!isDev) {
      this.currentSession = null;
    }

    if (apiClient.hasStoredCredentials()) {
      void this.restoreBackendSession();
    }
  }

  /**
   * Synchronizes and validates the active session against GET /api/v1/me.
   */
  public async restoreBackendSession(): Promise<AuthSession | null> {
    if (typeof fetch === 'undefined') {
      return this.currentSession;
    }
    if (this.restorePromise) return this.restorePromise;

    this.restorePromise = (async () => {
      const ss = this.getSessionStore();
      let mode: string | null = null;
      try {
        mode = ss?.getItem(this.STORAGE_KEY_MODE) || localStorage.getItem(this.STORAGE_KEY_MODE);
      } catch {
        mode = null;
      }

      try {
        const meRes = await apiClient.me();
        apiClient.setTokens(meRes.csrf_token);
        const existingEmail =
          this.currentSession && !this.currentSession.isDemoSession
            ? this.currentSession.user.email
            : undefined;
        const session = await this.buildSessionFromLoginResponse(meRes, existingEmail);
        this.currentSession = session;
        this.saveBackendSnapshot(session);
        this.notifyListeners();
        return session;
      } catch (err) {
        if (err instanceof ApiError && err.status === 401) {
          apiClient.setTokens(null, null, null);
          if (mode === 'backend') {
            this.clearBackendStorage();
            this.currentSession = null;
            this.notifyListeners();
            return null;
          }
        }
        return this.currentSession;
      } finally {
        this.restorePromise = null;
      }
    })();

    return this.restorePromise;
  }

  public isDevelopmentDemo(): boolean {
    return Boolean(import.meta.env.DEV);
  }

  public isDemoSession(): boolean {
    return this.currentSession ? Boolean(this.currentSession.isDemoSession) : true;
  }

  public getCurrentUser(): User | null {
    return this.currentSession?.user || null;
  }

  public getCurrentSession(): AuthSession | null {
    return this.currentSession;
  }

  public getActiveMembership(): OrganizationMembership | null {
    if (!this.currentSession) return null;
    const { user, activeMembershipId } = this.currentSession;
    return user.memberships.find((m) => m.id === activeMembershipId) || user.memberships[0] || null;
  }

  public setActiveMembership(membershipId: string): boolean {
    if (!this.currentSession) return false;

    const membership = this.currentSession.user.memberships.find((m) => m.id === membershipId);
    if (!membership) return false;

    this.currentSession.activeMembershipId = membershipId;
    try {
      localStorage.setItem(this.STORAGE_KEY_MEMBERSHIP, membershipId);
      if (!this.currentSession.isDemoSession) {
        this.saveBackendSnapshot(this.currentSession);
      }
    } catch {
      // Ignore storage errors
    }

    this.notifyListeners();
    return true;
  }

  public async signIn(credentials: {
    email?: string;
    username?: string;
    password?: string;
    demoUserId?: string;
  }): Promise<AuthSession> {
    if (credentials.demoUserId) {
      const user = DEMO_USERS.find((u) => u.id === credentials.demoUserId);
      if (!user || user.memberships.length === 0) {
        throw new Error('کاربر دمو یافت نشد.');
      }
      const primaryMembership = user.memberships.find((m) => m.isPrimary) || user.memberships[0]!;
      this.currentSession = {
        user,
        activeMembershipId: primaryMembership.id,
        isDemoSession: true,
      };
      try {
        this.getSessionStore()?.setItem(this.STORAGE_KEY_MODE, 'demo');
        this.getSessionStore()?.removeItem(this.STORAGE_KEY_BACKEND_SNAPSHOT);
        localStorage.setItem(this.STORAGE_KEY_MODE, 'demo');
        localStorage.setItem(this.STORAGE_KEY_USER, user.id);
        localStorage.setItem(this.STORAGE_KEY_MEMBERSHIP, primaryMembership.id);
      } catch {
        // Ignore storage errors
      }
      this.notifyListeners();
      return this.currentSession;
    }

    const identifier = (credentials.email || credentials.username || '').trim();
    if (!identifier || !credentials.password) {
      throw new Error('لطفاً نام کاربری و کلمه عبور را وارد نمایید.');
    }

    const loginRes = await apiClient.login(identifier, credentials.password);
    if (!loginRes || !loginRes.user) {
      throw new Error('پاسخ معتبری از سرور احراز هویت دریافت نشد.');
    }

    const session = await this.buildSessionFromLoginResponse(loginRes, identifier);
    if (session.user.memberships.length === 0) {
      await apiClient.logout().catch(() => undefined);
      throw new Error('حساب کاربری شما عضویت فعالی در هیچ سازمانی ندارد.');
    }

    this.currentSession = session;
    this.saveBackendSnapshot(session);
    this.notifyListeners();
    return session;
  }

  public async signOut(): Promise<void> {
    const wasBackend = this.currentSession && !this.currentSession.isDemoSession;
    if (wasBackend || apiClient.hasStoredCredentials()) {
      try {
        await apiClient.logout();
      } catch {
        apiClient.setTokens(null, null, null);
      }
    }
    this.currentSession = null;
    this.clearBackendStorage();
    this.notifyListeners();
  }

  /**
   * Switch active demo user identity explicitly for UI exploration/testing.
   */
  public switchDemoUser(userId: string): AuthSession | null {
    const user = DEMO_USERS.find((u) => u.id === userId);
    if (!user || user.memberships.length === 0) return null;

    const primaryMembership =
      user.memberships.find((m) => m.isPrimary) || user.memberships[0]!;

    this.currentSession = {
      user,
      activeMembershipId: primaryMembership.id,
      isDemoSession: true,
    };

    try {
      this.getSessionStore()?.setItem(this.STORAGE_KEY_MODE, 'demo');
      this.getSessionStore()?.removeItem(this.STORAGE_KEY_BACKEND_SNAPSHOT);
      localStorage.setItem(this.STORAGE_KEY_MODE, 'demo');
      localStorage.setItem(this.STORAGE_KEY_USER, user.id);
      localStorage.setItem(this.STORAGE_KEY_MEMBERSHIP, primaryMembership.id);
    } catch {
      // Ignore storage errors
    }

    this.notifyListeners();
    return this.currentSession;
  }

  public onAuthStateChanged(listener: AuthStateListener): () => void {
    this.listeners.add(listener);
    return () => {
      this.listeners.delete(listener);
    };
  }

  private notifyListeners(): void {
    this.listeners.forEach((listener) => listener(this.currentSession));
  }
}

export const authService = new AuthService();
