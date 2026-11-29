# Login sistemi ↔ Supabase — canlı xəritə və idarəetmə siyahısı

> **STATUS (2026-11-29): canlı sənəd.** Login sistemi tamamilə Supabase
> üzərindədir — bütün parol yoxlamaları, Google/Apple OAuth rəqsləri və
> hesab yaradılmaları Supabase Auth (GoTrue) API-lərindən keçir; heç bir
> credential backend-də saxlanmır və ya backend tərəfindən yoxlanmır.
> Bu sənəd hər auth-a toxunan dəyişiklikdən sonra yenilənməlidir.

## 1. Axın xəritəsi — hansı çağırış hara gedir

| Əməliyyat | Frontend | Backend (Rust, :3030) | Supabase çağırışı |
|---|---|---|---|
| Parolla giriş | `POST /api/auth/login` | `routes/auth.rs::login` | `POST {SUPABASE_URL}/auth/v1/token?grant_type=password` (parolu GoTrue yoxlayır) + `GET /auth/v1/admin/users` (hesab axtarışı) |
| Qeydiyyat | `POST /api/auth/signup` | `routes/auth.rs::signup` | `POST /auth/v1/admin/users` (hesabı GoTrue yaradır, parol bcrypt ilə Supabase-də hash-lənir) |
| **Google/Apple düyməsi** | `window.location → GET /api/auth/oauth/google` | `routes/auth.rs::oauth_start` | 302 → **`{SUPABASE_URL}/auth/v1/authorize?provider=google&redirect_to=…&code_challenge=…&code_challenge_method=S256`** (PKCE) |
| OAuth geri dönüşü | brauzer: `GET /api/auth/callback?code=…` | `routes/auth.rs::callback` | `POST /auth/v1/token?grant_type=pkce` — kod GoTrue ilə dəyişdirilir (`supa.rs::pkce_exchange`) |
| Təsdiq linki | `GET /api/auth/verify?token=…` | `routes/auth.rs::verify` | `PUT /auth/v1/admin/users/{id}` → `email_confirm: true` |
| Sessiya | `pl_session` cookie (HttpOnly) | `session.rs` | Sətirlər Supabase Postgres-də: `public.sessions` (hash-lənmiş token) |
| Profil / cihazlar / məzmun | `/api/me/*`, `/api/*` | bütün route-lar | PostgREST (`/rest/v1/*`), service_role açarı |

Vacib nüanslar:

- **Brauzer heç vaxt Supabase-ə birbaşa bağlanmır** — bütün çağırışlar
  backend-dən keçir (service_role açarı yalnız backend-də yaşayır,
  client-ə heç vaxt getmir).
- **PKCE rəqsi tam Supabase vasitəçiliyi ilə**: backend `code_verifier`
  yaradır → `pl_oauth` cookie-də saxlayır → brauzer Supabase
  `/authorize`-a gedir → Google razılıq verir → Supabase `?code=…` ilə
  bizim callback-ə qaytarır → backend kodu GoTrue `grant_type=pkce` ilə
  dəyişir. Kod bir dəfəlikdir və verifier-siz işləmir.
- **Təsdiq maili** Brevo ilə backend-dən göndərilir (1 həftəlik link,
  hash-i `public.email_verifications` cədvəlində) — amma **hesabın özü
  və `email_confirm` bayrağı Supabase Auth-da** yaşayır. Bu bilərəkdən
  belədir: Supabase-in daxili SMTP-si ciddi limitlidir, Brevo isə
  production üçün etibarlıdır.

## 2. v6.0 yenilikləri (bu round)

1. **Authorize preflight** (`routes/auth.rs::authorize_preflight`):
   Google düyməsi basılanda backend əvvəlcən eyni `/authorize` URL-inə
   yönləndirməsiz bir GET atır (60 saniyəlik keş). Supabase 4xx cavab
   versə (provayder deaktivdir / callback URL icazə siyahısında deyil),
   istifadəçi Supabase-in çiy JSON xəta səhifəsində itmək əvəzinə
   aydın AZ/EN/RU mesajı ilə login səhifəsinə qayıdır:
   `?error=oauth_provider`. 5xx/şəbəkə xətası → köhnə ümumi
   `?error=oauth`.
2. **Fərqləndirilmiş xəta kodları**: callback-də kod dəyişməsi alınmadıqda
   `?error=oauth_exchange` (kod köhnəlib/etibarsızdır) — login forması
   üçün dəqiq mesaj.
3. **Admin konsolunda canlı əlaqə paneli** (`/az/admin`, 04-cü bölmə):
   Rejim (layihə/emulyator), layihə hostu, GoTrue `/auth/v1/health` və
   PostgREST `/rest/v1/` zondlarıri — "backend Supabase-yə qoşulubmu?"
   sualına bir baxışda cavab.
4. **Header pariteti**: `/token` grant-ları indi həm `apikey`, həm
   `Authorization: Bearer` daşıyır (rəsmi client-lərin çağırış forması).

## 3. Supabase dashboard siyahısı (yalnız siz edə bilərsiniz)

Google login production-da işləməsi üçün **Supabase dashboard-da**
 bunlar olmalıdır:

1. **Authentication → Providers → Google**: aktiv + Client ID / Client
   Secret (Google Cloud Console-dan; orada Supabase-in öz callback URL-i
   — `https://zfoafweipekpuqsfsype.supabase.co/auth/v1/callback` —
   Google tərəfində qeydiyyatda olmalıdır).
2. **Authentication → URL Configuration → Redirect URLs** siyahısında:
   - `https://prelife.net/api/auth/callback`
   - `https://www.prelife.net/api/auth/callback` (www variantı istifadə
     olunursa)
   - `https://prelife.onrender.com/api/auth/callback`
   Yoxdursa Supabase `/authorize`-u rədd edir → bizim preflight bunu
   tutub login səhifəsində `oauth_provider` mesajı göstərir.
3. **Render env-ləri**: `SUPABASE_URL`, `SUPABASE_SERVICE_ROLE_KEY`,
   `PUBLIC_URL` (deploy default-u artıq verir), `BREVO_API_KEY`.

Yoxlama: `/az/admin` → "Backend ↔ Supabase" paneli hər iki zond "Qoşulub"
deməli; sonra login səhifəsində Google düyməsi.

## 4. Sandbox (dev) fərqi

`SUPABASE_EMU=1` rejimində eyni axınlar daxili emulyatordan keçir
(`/api/supa-emu/auth/v1/authorize` — qərar səhifəsi); preflight bu
rejimdə ölüdür. Production-da (`NODE_ENV=production` + real env) hər
çağırış yuxarıdakı cədvəldəki real Supabase API-lərinə gedir.

## 5. Dəyişiklik qaydası (auth-a toxunan hər iş üçün)

1. `mini-services/prelife-api/src/routes/auth.rs` + `src/supa.rs` —
   yalnız GoTrue API formalarını saxla (grant_type / admin/users).
2. Login forması (`src/components/AuthForm.tsx`) + `messages/*.json`
   (3 dil) — xəta kodları `authPage.errors.*` açarları ilə üst-üstə
   düşməlidir.
3. `bun run lint` (sandbox) + Render build (Rust compile qapısı —
   sandbox-da cargo yoxdur).
4. `/az/admin` əlaqə paneli + Google düyməsi yoxlaması.
