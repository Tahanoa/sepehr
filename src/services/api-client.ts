export type BackendRole =
  | 'org_admin'
  | 'instructor'
  | 'learner'
  | 'guardian'
  | 'platform_operator';

export interface BackendUserDto {
  id: string;
  display_name: string;
  status: 'active' | 'suspended' | 'deleted';
}

export interface BackendMembershipDto {
  id: string;
  organization_id: string;
  user_id: string;
  role: BackendRole;
  status: 'active' | 'suspended' | 'revoked';
  created_at: string;
}

export interface LoginResponse {
  user: BackendUserDto;
  memberships: BackendMembershipDto[];
  csrf_token: string;
}

export interface BackendOrgDto {
  id: string;
  name: string;
  status: string;
  storage_quota_bytes: number;
  used_quota_bytes: number;
  max_video_height: number;
  audit_retention_days: number;
  p2p_enabled: boolean;
  created_at: string;
}

export interface PowChallengeResponse {
  challenge: string;
  difficulty_bits: number;
  expires_at: string;
}

export interface TokenPairResponse {
  access_token: string;
  refresh_token: string;
  expires_in_secs: number;
  token_type: string;
}

export interface BackendCourseDto {
  id: string;
  organization_id: string;
  title: string;
  status: string;
  created_at: string;
}

export interface BackendClassDto {
  id: string;
  organization_id: string;
  course_id: string;
  title: string;
  instructor_user_id: string | null;
  status: string;
  created_at: string;
}

export interface CursorPage<T> {
  items: T[];
  next_cursor: string | null;
}

export type ChannelVisibility = 'private' | 'class_scoped' | 'org_public';

export interface BackendChannelDto {
  id: string;
  organization_id: string;
  class_id: string | null;
  name: string;
  visibility: ChannelVisibility;
  last_seq: number;
}

export interface BackendMessageDto {
  id: string;
  channel_id: string;
  seq: number;
  sender_id: string;
  body: string;
  attachment_asset_id: string | null;
  version: number;
  deleted: boolean;
  created_at: string;
  edited_at: string | null;
}

export interface WsEventEnvelope {
  version: number;
  event_id: string;
  type: string;
  channel_id: string;
  seq: number;
  occurred_at: string;
  payload: Record<string, unknown>;
}

export class ApiError extends Error {
  readonly status: number;
  readonly code: string;
  readonly requestId?: string | undefined;

  constructor(status: number, code: string, message: string, requestId?: string) {
    super(message);
    this.name = 'ApiError';
    this.status = status;
    this.code = code;
    this.requestId = requestId;
  }
}

function mapApiErrorMessage(status: number, code: string, fallbackMessage: string): string {
  switch (code) {
    case 'INVALID_CREDENTIALS':
      return 'نام کاربری یا کلمه عبور وارد شده صحیح نمی‌باشد.';
    case 'UNAUTHENTICATED':
    case 'TOKEN_REUSE_DETECTED':
      return 'نشست کاربری معتبر نیست یا منقضی شده است. لطفاً مجدداً وارد شوید.';
    case 'ACCESS_DENIED':
    case 'FORBIDDEN':
      return 'شما دسترسی لازم برای انجام این عملیات را ندارید.';
    case 'VALIDATION_ERROR':
    case 'INVALID_INPUT':
      return fallbackMessage || 'اطلاعات واردشده معتبر نیست.';
    case 'RATE_LIMITED':
      return 'تعداد درخواست‌ها بیش از حد مجاز است. لطفاً چند لحظه صبر کنید.';
    case 'POW_REQUIRED':
      return 'تایید امنیتی اثبات کار (PoW) الزامی است و با موفقیت انجام نشد.';
    case 'NOT_FOUND':
      return 'مورد درخواستی در پایگاه داده یافت نشد.';
    case 'CONFLICT':
      return 'تداخل در ثبت اطلاعات رخ داده است.';
    case 'BACKEND_UNREACHABLE':
    case 'SERVICE_UNAVAILABLE':
    case 'DEPENDENCY_NOT_READY':
      return 'سرویس بک‌اند یا پایگاه داده موقتاً در دسترس نیست.';
    default:
      break;
  }

  if (status === 401) return 'احراز هویت انجام نشد یا نشست شما منقضی شده است.';
  if (status === 403) return 'دسترسی به این بخش مجاز نیست.';
  if (status === 422 || status === 400) return fallbackMessage || 'درخواست ارسالی معتبر نیست.';
  if (status === 429) return 'تعداد تلاش‌ها بیش از حد مجاز است.';
  if (status >= 500) return `خطای داخلی سرور (${status}).`;
  return fallbackMessage || `خطای سرور (${status})`;
}

export async function solvePow(challenge: string, bits: number): Promise<string> {
  const enc = new TextEncoder();
  for (let counter = 0; ; counter++) {
    const candidate = `${challenge}:${counter}`;
    const hash = new Uint8Array(await crypto.subtle.digest('SHA-256', enc.encode(candidate)));
    let zeroBits = 0;
    for (const byte of hash) {
      if (byte === 0) {
        zeroBits += 8;
      } else {
        zeroBits += Math.clz32(byte) - 24;
        break;
      }
    }
    if (zeroBits >= bits) return candidate;
  }
}

const CSRF_STORAGE_KEY = 'polaris_csrf_token';
const DPOP_STORAGE_KEY = 'polaris_dpop_public_key';

export class ApiClient {
  private readonly baseUrl: string;
  private csrfToken: string | null = null;
  private bearerToken: string | null = null;
  private refreshToken: string | null = null;
  private dpopPublicKey: string | null = null;
  private refreshInFlight: Promise<boolean> | null = null;
  private sessionExpiredHandler: (() => void) | null = null;

  constructor(baseUrl?: string) {
    this.baseUrl = (baseUrl || '').replace(/\/+$/, '');
    this.loadSessionContext();
  }

  private getSessionStorage(): Storage | null {
    try {
      return typeof sessionStorage !== 'undefined' ? sessionStorage : null;
    } catch {
      return null;
    }
  }

  private loadSessionContext(): void {
    const store = this.getSessionStorage();
    if (!store) return;
    try {
      this.csrfToken = store.getItem(CSRF_STORAGE_KEY);
      this.dpopPublicKey = store.getItem(DPOP_STORAGE_KEY);
    } catch {
      // Storage unavailable
    }
  }

  private ensureDpopKeyMaterial(): string {
    if (this.dpopPublicKey) return this.dpopPublicKey;
    const key =
      typeof crypto !== 'undefined' && typeof crypto.randomUUID === 'function'
        ? `sepehr-dpop-${crypto.randomUUID()}`
        : `sepehr-dpop-${Date.now()}`;
    this.dpopPublicKey = key;
    const store = this.getSessionStorage();
    try {
      store?.setItem(DPOP_STORAGE_KEY, key);
    } catch {
      // Ignore storage error
    }
    return key;
  }

  public setSessionExpiredHandler(handler: () => void): void {
    this.sessionExpiredHandler = handler;
  }

  public hasStoredCredentials(): boolean {
    return Boolean(this.csrfToken || this.bearerToken || this.refreshToken);
  }

  public setTokens(
    csrfToken: string | null,
    bearerToken?: string | null,
    refreshToken?: string | null,
  ): void {
    this.csrfToken = csrfToken;
    const store = this.getSessionStorage();
    try {
      if (csrfToken) {
        store?.setItem(CSRF_STORAGE_KEY, csrfToken);
      } else {
        store?.removeItem(CSRF_STORAGE_KEY);
        store?.removeItem(DPOP_STORAGE_KEY);
        this.dpopPublicKey = null;
      }
    } catch {
      // Ignore storage failures
    }

    if (bearerToken !== undefined) {
      this.bearerToken = bearerToken;
    }
    if (refreshToken !== undefined) {
      this.refreshToken = refreshToken;
    }
  }

  public async checkHealth(): Promise<{ live: boolean; ready: boolean }> {
    const checkEndpoint = async (path: string, expectedStatus: string): Promise<boolean> => {
      try {
        const res = await fetch(`${this.baseUrl}${path}`, { method: 'GET' });
        if (!res.ok) return false;
        const contentType = res.headers.get('content-type') || '';
        if (!contentType.includes('application/json')) return false;
        const data = (await res.json()) as { status?: string };
        return data?.status === expectedStatus;
      } catch {
        return false;
      }
    };

    const [live, ready] = await Promise.all([
      checkEndpoint('/health/live', 'ok'),
      checkEndpoint('/health/ready', 'ready'),
    ]);
    return { live, ready };
  }

  private async tryRefreshSessionTokens(): Promise<boolean> {
    if (!this.refreshToken) return false;
    if (this.refreshInFlight) return this.refreshInFlight;

    const currentRefresh = this.refreshToken;
    const dpopKey = this.ensureDpopKeyMaterial();
    this.refreshInFlight = (async () => {
      try {
        const res = await fetch(`${this.baseUrl}/api/v1/auth/tokens/refresh`, {
          method: 'POST',
          headers: { 'Content-Type': 'application/json' },
          credentials: 'include',
          body: JSON.stringify({ refresh_token: currentRefresh, dpop_public_key: dpopKey }),
        });
        if (!res.ok) {
          this.bearerToken = null;
          this.refreshToken = null;
          return false;
        }
        const pair = (await res.json()) as TokenPairResponse;
        if (pair?.access_token && pair?.refresh_token) {
          this.setTokens(this.csrfToken, pair.access_token, pair.refresh_token);
          return true;
        }
        return false;
      } catch {
        return false;
      } finally {
        this.refreshInFlight = null;
      }
    })();

    return this.refreshInFlight;
  }

  public async request<T>(
    method: string,
    path: string,
    body?: unknown,
    idempotencyKey?: string,
    extraHeaders?: Record<string, string>,
    allowRefreshRetry = true,
    signal?: AbortSignal,
  ): Promise<T> {
    const headers: Record<string, string> = { ...(extraHeaders ?? {}) };
    if (body !== undefined) {
      headers['Content-Type'] = 'application/json';
    }
    if (this.bearerToken) {
      headers['Authorization'] = `Bearer ${this.bearerToken}`;
      if (this.dpopPublicKey) {
        headers['X-DPoP-Public-Key'] = this.dpopPublicKey;
      }
    }
    if (method !== 'GET' && method !== 'HEAD' && this.csrfToken) {
      headers['X-CSRF-Token'] = this.csrfToken;
    }
    if (idempotencyKey) {
      headers['Idempotency-Key'] = idempotencyKey;
    }

    let response: Response;
    try {
      const init: RequestInit = {
        method,
        headers,
        credentials: 'include',
      };
      if (signal) {
        init.signal = signal;
      }
      if (body !== undefined) {
        init.body = JSON.stringify(body);
      }
      response = await fetch(`${this.baseUrl}${path}`, init);
    } catch (err) {
      if (err instanceof DOMException && err.name === 'AbortError') {
        throw err;
      }
      const msg = err instanceof Error ? err.message : 'ارتباط با سرور برقرار نشد.';
      throw new ApiError(0, 'NETWORK_ERROR', `خطای شبکه در اتصال به سرور: ${msg}`);
    }

    if (
      response.status === 401 &&
      allowRefreshRetry &&
      this.refreshToken &&
      !path.startsWith('/api/v1/auth/login') &&
      !path.startsWith('/api/v1/auth/tokens/refresh')
    ) {
      const refreshed = await this.tryRefreshSessionTokens();
      if (refreshed) {
        return this.request<T>(method, path, body, idempotencyKey, extraHeaders, false, signal);
      }
      this.setTokens(null, null, null);
      this.sessionExpiredHandler?.();
    } else if (
      response.status === 401 &&
      allowRefreshRetry &&
      !path.startsWith('/api/v1/auth/login') &&
      !path.startsWith('/api/v1/auth/tokens/refresh') &&
      !path.startsWith('/api/v1/me')
    ) {
      this.setTokens(null, null, null);
      this.sessionExpiredHandler?.();
    }

    if (!response.ok) {
      let code = response.status === 502 ? 'BACKEND_UNREACHABLE' : 'HTTP_ERROR';
      let message = '';
      let requestId: string | undefined;

      const contentType = response.headers.get('content-type') || '';
      if (contentType.includes('application/json')) {
        try {
          const envelope = await response.json();
          if (envelope && envelope.error) {
            code = envelope.error.code || code;
            message = envelope.error.message || '';
            requestId = envelope.error.request_id;
          }
        } catch {
          // Malformed JSON error body
        }
      }

      throw new ApiError(
        response.status,
        code,
        mapApiErrorMessage(response.status, code, message || response.statusText),
        requestId,
      );
    }

    if (response.status === 204) {
      return undefined as T;
    }
    return (await response.json()) as T;
  }

  public async powChallenge(): Promise<PowChallengeResponse> {
    return this.request<PowChallengeResponse>(
      'GET',
      '/api/v1/auth/pow-challenge',
      undefined,
      undefined,
      undefined,
      false,
    );
  }

  public async login(usernameOrEmail: string, password: string): Promise<LoginResponse> {
    let powSolution: string | undefined;

    try {
      const challengeRes = await this.powChallenge();
      if (challengeRes && challengeRes.challenge) {
        powSolution = await solvePow(challengeRes.challenge, challengeRes.difficulty_bits);
      }
    } catch {
      // Proceed without PoW header when challenge is not required
    }

    const extra = powSolution ? { 'X-STT-BE-PoW': powSolution } : undefined;
    const res = await this.request<LoginResponse>(
      'POST',
      '/api/v1/auth/login',
      { username_or_email: usernameOrEmail, password },
      undefined,
      extra,
      false,
    );

    this.setTokens(res.csrf_token, null, null);
    try {
      const tokenPair = await this.exchangeTokens();
      if (tokenPair?.access_token) {
        this.setTokens(res.csrf_token, tokenPair.access_token, tokenPair.refresh_token);
      }
    } catch {
      // HttpOnly session cookie remains active
    }

    return res;
  }

  public async exchangeTokens(): Promise<TokenPairResponse> {
    const dpopKey = this.ensureDpopKeyMaterial();
    return this.request<TokenPairResponse>(
      'POST',
      '/api/v1/auth/tokens/exchange',
      { dpop_public_key: dpopKey },
      undefined,
      undefined,
      false,
    );
  }

  public async me(signal?: AbortSignal): Promise<LoginResponse> {
    return this.request<LoginResponse>('GET', '/api/v1/me', undefined, undefined, undefined, true, signal);
  }

  public async logout(): Promise<void> {
    try {
      await this.request('POST', '/api/v1/auth/logout', undefined, undefined, undefined, false);
    } finally {
      this.setTokens(null, null, null);
    }
  }

  public async getOrganization(orgId: string, signal?: AbortSignal): Promise<BackendOrgDto> {
    return this.request<BackendOrgDto>(
      'GET',
      `/api/v1/organizations/${orgId}`,
      undefined,
      undefined,
      undefined,
      true,
      signal,
    );
  }

  public async createOrganization(name: string): Promise<BackendOrgDto> {
    return this.request<BackendOrgDto>('POST', '/api/v1/organizations', { name }, crypto.randomUUID());
  }

  public async listCourses(
    orgId: string,
    cursor?: string | null,
    limit = 50,
    signal?: AbortSignal,
  ): Promise<CursorPage<BackendCourseDto>> {
    const params = new URLSearchParams();
    params.set('limit', String(limit));
    if (cursor) params.set('cursor', cursor);
    return this.request<CursorPage<BackendCourseDto>>(
      'GET',
      `/api/v1/organizations/${orgId}/courses?${params.toString()}`,
      undefined,
      undefined,
      undefined,
      true,
      signal,
    );
  }

  public async listAllCourses(orgId: string, signal?: AbortSignal): Promise<BackendCourseDto[]> {
    const all: BackendCourseDto[] = [];
    let cursor: string | null = null;
    do {
      const page = await this.listCourses(orgId, cursor, 50, signal);
      all.push(...(page.items || []));
      cursor = page.next_cursor;
    } while (cursor);
    return all;
  }

  public async createCourse(orgId: string, title: string): Promise<BackendCourseDto> {
    return this.request<BackendCourseDto>(
      'POST',
      `/api/v1/organizations/${orgId}/courses`,
      { title },
      crypto.randomUUID(),
    );
  }

  public async listClasses(
    orgId: string,
    cursor?: string | null,
    limit = 50,
    signal?: AbortSignal,
  ): Promise<CursorPage<BackendClassDto>> {
    const params = new URLSearchParams();
    params.set('limit', String(limit));
    if (cursor) params.set('cursor', cursor);
    return this.request<CursorPage<BackendClassDto>>(
      'GET',
      `/api/v1/organizations/${orgId}/classes?${params.toString()}`,
      undefined,
      undefined,
      undefined,
      true,
      signal,
    );
  }

  public async listAllClasses(orgId: string, signal?: AbortSignal): Promise<BackendClassDto[]> {
    const all: BackendClassDto[] = [];
    let cursor: string | null = null;
    do {
      const page = await this.listClasses(orgId, cursor, 50, signal);
      all.push(...(page.items || []));
      cursor = page.next_cursor;
    } while (cursor);
    return all;
  }

  public async createClass(
    orgId: string,
    payload: { course_id: string; title: string; instructor_user_id?: string | null },
  ): Promise<BackendClassDto> {
    return this.request<BackendClassDto>(
      'POST',
      `/api/v1/organizations/${orgId}/classes`,
      {
        course_id: payload.course_id,
        title: payload.title,
        instructor_user_id: payload.instructor_user_id ?? null,
      },
      crypto.randomUUID(),
    );
  }

  public async createChannel(
    orgId: string,
    payload: {
      class_id?: string | null;
      name: string;
      visibility: ChannelVisibility;
      member_user_ids?: string[];
    },
  ): Promise<BackendChannelDto> {
    return this.request<BackendChannelDto>(
      'POST',
      `/api/v1/organizations/${orgId}/channels`,
      {
        class_id: payload.class_id ?? null,
        name: payload.name,
        visibility: payload.visibility,
        member_user_ids: payload.member_user_ids ?? [],
      },
      crypto.randomUUID(),
    );
  }

  public async listMessages(
    channelId: string,
    query?: { before_seq?: number; after_seq?: number; limit?: number },
    signal?: AbortSignal,
  ): Promise<BackendMessageDto[]> {
    const params = new URLSearchParams();
    if (query?.before_seq !== undefined) params.set('before_seq', String(query.before_seq));
    if (query?.after_seq !== undefined) params.set('after_seq', String(query.after_seq));
    if (query?.limit !== undefined) params.set('limit', String(query.limit));
    const qs = params.toString();
    return this.request<BackendMessageDto[]>(
      'GET',
      `/api/v1/channels/${channelId}/messages${qs ? `?${qs}` : ''}`,
      undefined,
      undefined,
      undefined,
      true,
      signal,
    );
  }

  public async sendMessage(channelId: string, text: string): Promise<BackendMessageDto> {
    return this.request<BackendMessageDto>(
      'POST',
      `/api/v1/channels/${channelId}/messages`,
      { body: text, attachment_asset_id: null },
      crypto.randomUUID(),
    );
  }

  public async updateReadReceipt(channelId: string, lastReadSeq: number): Promise<void> {
    await this.request<unknown>(
      'PUT',
      `/api/v1/channels/${channelId}/receipts`,
      { last_read_seq: lastReadSeq },
    );
  }

  public openChannelWebSocket(channelId: string): WebSocket | null {
    if (typeof window === 'undefined' || typeof WebSocket === 'undefined') return null;
    const proto = window.location.protocol === 'https:' ? 'wss:' : 'ws:';
    const host = this.baseUrl ? new URL(this.baseUrl).host : window.location.host;
    return new WebSocket(`${proto}//${host}/api/v1/channels/${channelId}/ws`);
  }
}

export const apiClient = new ApiClient();
