// Author: ahura
export type RoleDto =
  | "org_admin"
  | "instructor"
  | "learner"
  | "guardian"
  | "platform_operator";

export interface ErrorDetail {
  field: string | null;
  reason: string;
}

export interface ApiErrorBody {
  code: string;
  message: string;
  request_id: string;
  details: ErrorDetail[];
}

export interface ApiErrorEnvelope {
  error: ApiErrorBody;
}

export interface UserDto {
  id: string;
  display_name: string;
  status: "active" | "suspended" | "deleted";
}

export interface MembershipDto {
  id: string;
  organization_id: string;
  user_id: string;
  role: RoleDto;
  status: "active" | "suspended" | "revoked";
  created_at: string;
}

export interface PowChallengeResponse {
  challenge: string;
  difficulty_bits: number;
  expires_at: string;
}

export interface LoginRequest {
  username_or_email: string;
  password: string;
}

export interface LoginResponse {
  user: UserDto;
  memberships: MembershipDto[];
  csrf_token: string;
}

export type MeResponse = LoginResponse;

export interface TokenExchangeRequest {
  dpop_public_key?: string | null;
}

export interface RefreshTokenRequest {
  refresh_token: string;
  dpop_public_key?: string | null;
}

export interface TokenPairResponse {
  access_token: string;
  refresh_token: string;
  expires_in_secs: number;
  token_type: string;
}

export interface OrgDto {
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

export interface UpdateOrgSettingsRequest {
  p2p_enabled: boolean;
}

export interface CourseDto {
  id: string;
  organization_id: string;
  title: string;
  status: string;
  created_at: string;
}

export interface CursorPage<T> {
  items: T[];
  next_cursor: string | null;
}

export interface MessageDto {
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

export interface InitiateUploadRequest {
  organization_id: string;
  class_id?: string | null;
  filename: string;
  content_type: string;
  size_bytes: number;
  sha256_hex: string;
  part_count?: number;
}

export interface UploadPartUrlDto {
  part_number: number;
  upload_url: string;
}

export interface InitiateUploadResponse {
  asset_id: string;
  upload_id: string;
  parts: UploadPartUrlDto[];
  expires_at: string;
}

export interface LowBandwidthHintsDto {
  audio_fallback_url: string | null;
  lowest_video_rendition: string;
  recommended_start_bandwidth_bps: number;
  supports_byte_range: boolean;
  frag_timeout_ms: number;
  target_segment_duration_secs: number;
}

export interface PlaybackAuthorizationResponse {
  asset_id: string;
  master_playlist_url: string;
  p2p_hashes_url: string;
  p2p_enabled: boolean;
  low_bandwidth_hints: LowBandwidthHintsDto;
  expires_at: string;
}

export interface P2pRendezvousResponse {
  asset_id: string;
  version: number;
  swarm_id: string;
  rendezvous_token: string;
  tracker_url: string;
  ice_servers: string[];
  expires_at: string;
}

export interface JoinLiveSessionResponse {
  session_id: string;
  provider: string;
  room_name: string;
  endpoint_url: string;
  participant_token: string;
  expires_at: string;
}

export interface HreflangAlternateDto {
  hreflang: string;
  href: string;
}

export interface SeoPayloadDto {
  title: string;
  meta_description: string;
  canonical_url: string;
  robots: string;
  hreflang_alternates: HreflangAlternateDto[];
  open_graph: Record<string, string>;
  twitter_card: Record<string, string>;
  json_ld_graph: Record<string, unknown>;
  geo_citation_summary: string;
  geo_key_facts: string[];
  updated_at: string;
}

export class SttBeApiError extends Error {
  readonly status: number;
  readonly code: string;
  readonly requestId?: string;

  constructor(status: number, code: string, message: string, requestId?: string) {
    super(message);
    this.name = "SttBeApiError";
    this.status = status;
    this.code = code;
    this.requestId = requestId;
  }
}

export class SttBeClient {
  private readonly baseUrl: string;
  private csrfToken: string | null = null;
  private bearerToken: string | null = null;
  private dpopPublicKey: string | null = null;

  constructor(baseUrl: string) {
    this.baseUrl = baseUrl.replace(/\/+$/, "");
  }

  setCsrfToken(token: string): void {
    this.csrfToken = token;
  }

  setBearerToken(token: string | null, dpopPublicKey?: string | null): void {
    this.bearerToken = token;
    this.dpopPublicKey = dpopPublicKey ?? null;
  }

  private async request<T>(
    method: string,
    path: string,
    body?: unknown,
    idempotencyKey?: string,
    extraHeaders?: Record<string, string>,
  ): Promise<T> {
    const headers: Record<string, string> = { ...(extraHeaders ?? {}) };
    if (body !== undefined) {
      headers["Content-Type"] = "application/json";
    }
    if (this.bearerToken) {
      headers["Authorization"] = `Bearer ${this.bearerToken}`;
      if (this.dpopPublicKey) {
        headers["X-DPoP-Public-Key"] = this.dpopPublicKey;
      }
    } else if (method !== "GET" && method !== "HEAD" && this.csrfToken) {
      headers["X-CSRF-Token"] = this.csrfToken;
    }
    if (idempotencyKey) {
      headers["Idempotency-Key"] = idempotencyKey;
    }

    let response: Response;
    try {
      response = await fetch(`${this.baseUrl}${path}`, {
        method,
        headers,
        credentials: "include",
        body: body !== undefined ? JSON.stringify(body) : undefined,
      });
    } catch (err) {
      const msg = err instanceof Error ? err.message : "network request failed";
      throw new SttBeApiError(0, "NETWORK_ERROR", msg);
    }

    if (!response.ok) {
      try {
        const envelope = (await response.json()) as ApiErrorEnvelope;
        throw new SttBeApiError(
          response.status,
          envelope.error.code,
          envelope.error.message,
          envelope.error.request_id,
        );
      } catch (err) {
        if (err instanceof SttBeApiError) {
          throw err;
        }
        throw new SttBeApiError(response.status, "HTTP_ERROR", response.statusText);
      }
    }

    if (response.status === 204) {
      return undefined as T;
    }
    return (await response.json()) as T;
  }

  async powChallenge(): Promise<PowChallengeResponse> {
    return this.request<PowChallengeResponse>("GET", "/api/v1/auth/pow-challenge");
  }

  async login(req: LoginRequest, powSolution?: string): Promise<LoginResponse> {
    const extra = powSolution ? { "X-STT-BE-PoW": powSolution } : undefined;
    const res = await this.request<LoginResponse>("POST", "/api/v1/auth/login", req, undefined, extra);
    this.csrfToken = res.csrf_token;
    return res;
  }

  async exchangeTokens(req: TokenExchangeRequest = {}): Promise<TokenPairResponse> {
    const pair = await this.request<TokenPairResponse>("POST", "/api/v1/auth/tokens/exchange", req);
    this.setBearerToken(pair.access_token, req.dpop_public_key);
    return pair;
  }

  async refreshTokens(req: RefreshTokenRequest): Promise<TokenPairResponse> {
    const pair = await this.request<TokenPairResponse>("POST", "/api/v1/auth/tokens/refresh", req);
    this.setBearerToken(pair.access_token, req.dpop_public_key);
    return pair;
  }

  async me(): Promise<MeResponse> {
    return this.request<MeResponse>("GET", "/api/v1/me");
  }

  async updateOrgSettings(orgId: string, req: UpdateOrgSettingsRequest): Promise<OrgDto> {
    return this.request<OrgDto>("PATCH", `/api/v1/organizations/${orgId}/settings`, req);
  }

  async listCourses(orgId: string, cursor?: string): Promise<CursorPage<CourseDto>> {
    const qs = cursor ? `?cursor=${encodeURIComponent(cursor)}` : "";
    return this.request<CursorPage<CourseDto>>("GET", `/api/v1/organizations/${orgId}/courses${qs}`);
  }

  async sendMessage(
    channelId: string,
    bodyText: string,
    idempotencyKey: string,
  ): Promise<MessageDto> {
    return this.request<MessageDto>(
      "POST",
      `/api/v1/channels/${channelId}/messages`,
      { body: bodyText },
      idempotencyKey,
    );
  }

  async initiateVodUpload(
    req: InitiateUploadRequest,
    idempotencyKey: string,
  ): Promise<InitiateUploadResponse> {
    return this.request<InitiateUploadResponse>(
      "POST",
      "/api/v1/assets/uploads",
      req,
      idempotencyKey,
    );
  }

  async authorizeVodPlayback(assetId: string): Promise<PlaybackAuthorizationResponse> {
    return this.request<PlaybackAuthorizationResponse>("GET", `/api/v1/assets/${assetId}/playback`);
  }

  async requestP2pRendezvous(assetId: string): Promise<P2pRendezvousResponse> {
    return this.request<P2pRendezvousResponse>("POST", "/api/v1/p2p/rendezvous", {
      asset_id: assetId,
    });
  }

  async joinLiveSession(sessionId: string): Promise<JoinLiveSessionResponse> {
    return this.request<JoinLiveSessionResponse>("POST", `/api/v1/live/sessions/${sessionId}/join`);
  }

  async getPublicOrgSeo(orgId: string): Promise<SeoPayloadDto> {
    return this.request<SeoPayloadDto>("GET", `/api/v1/public/seo/organizations/${orgId}`);
  }

  async getPublicCourseSeo(orgId: string, courseId: string): Promise<SeoPayloadDto> {
    return this.request<SeoPayloadDto>(
      "GET",
      `/api/v1/public/seo/organizations/${orgId}/courses/${courseId}`,
    );
  }
}
