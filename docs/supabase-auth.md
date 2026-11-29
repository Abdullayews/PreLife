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

## 4. Google hesab-seçimi ekranında brendinq (prelife.net + logo)

**Simptom:** Google düyməsi basılanda Google *"Choose an account to
continue to `zfoafweipekpuqsfsype.supabase.co`"* yazır — domain və logo
yoxdur.

**Səbəb:** Bu mətn Google tərəfindən göstərilir və **Google Cloud
Console-dakı OAuth consent screen brendinqindən** oxunur. Kod tərəfində
dəyişmir: OAuth redirect zənciri həmişə `{SUPABASE_URL}/auth/v1/authorize`
üzerindən keçdiyi üçün Google-un tanıdığı redirect hostu supabase
layihəsidir. Consent screen-də **App name + logo** konfiqurasiya olunmayıbsa
Google brendinq yerinə həmin redirect hostunu göstərir. App name verdiyiniz
anda Google onu göstərməyə başlayır.

**Vacib aydınlıq (2026-11-29, sahib sorğusu): console.cloud.google.com
avtorizasiya zəncirinin dayanacağı DEYİL.** Login bu gündə tamamilə
Supabase-dən keçir:

```
brauzer → GET /api/auth/oauth/google (bizim backend, :3030)
       → 302 {SUPABASE_URL}/auth/v1/authorize?provider=google… (PKCE)
       → Google hesab-seçimi ekranı (Google-un ÖZ səhifəsidir — onu
          Google çəkir, məzmunu Google-un bazasından oxuyur)
       → Supabase callback (redirect host: zfoafweipekpuqsfsype.supabase.co)
       → GET /api/auth/callback?code=… (bizim backend)
       → POST {SUPABASE_URL}/auth/v1/token?grant_type=pkce — token-i
          Supabase GoTrue verir → sessiya cookie + public.sessions
          (Supabase Postgres)
```

Kodda `accounts.google.com` / googleapis auth çağırışı **yoxdur** (grep
ilə doğrulanıb; keçən yalnız Google Fonts CSS və Gemini AI — auth-la
əlaqəsizdir). Backend yalnız Supabase API-lərinə danışır
(`config.rs::browser_auth_base` → `{SUPABASE_URL}/auth/v1`).
console.cloud.google.com yalnız **Google-un öz ekranında göstərdiyi
ad/logonun ayar səhifəsidir** — Supabase-in Google ilə danışarkən
istifadə etdiyi OAuth açarının Google tərəfindən qeydiyyatıdır. O
mətni/logonu Supabase dashboard-dan dəyişmək mümkün deyil. Google
login-in mövcudluğu üçün Google-da qeydiyyatlı bir OAuth client
məcburidir (Supabase-in öz "managed" client-i də bir Google client-idir,
sadəcə Supabase-ə məxsusdur) — "Google-a heç toxunmadan Google login"
mövcud deyil.

**Variantlar:**

- **A — heç nə etmə.** Auth onsuz da tam Supabase-dən keçir; heç bir
  dəyişiklik lazım deyil. Google-un seçim ekranı
  `zfoafweipekpuqsfsype.supabase.co` göstərməyə davam edəcək — bu,
  Google-un brendinqsiz client-lər üçün default davranışıdır;
  funksional təsiri yoxdur, yalnız kosmetikdir.
- **B — bir dəfəlik ~5 dəqiqəlik brendinq** (aşağıdakı addımlar):
  "…to continue to" sətrində PreLife/prelife.net + qızıl logonun
  görünməsinin **yeganə yolu**. Auth zənciri dəyişmir — yalnız
  Google-un öz ekranındakı ad/logo dəyişir. Konsola toxunmaq
  istəmirsənsə bu variantı keç.
- **C — Google düyməsini tam silmək.** Google inteqrasiyası heç
  olmasın: login yalnız e-poçt/şifrə (tam Supabase) + Apple ilə
  qalır. Apple düyməsi də silinsə heç bir üçüncü tərəf console
  qalmır. Kod dəyişikliyidir — istəndikdə implement olunur.

**Variant B-nin addımları (yalnız layihə sahibi edə bilər):**

Google Audience səhifəsində «To publish your app, you must complete
your configuration on the Branding page» görünməsə — Branding-in icmalı
sahələri (başlıca olaraq privacy policy link) tamamlanmayıb.

1. **console.cloud.google.com** → OAuth client-in yaşadığı layihə →
   **APIs & Services → OAuth consent screen** (yeni interfeysdə
   *Branding* tabı):
   - **App name**: `PreLife` — Google ekranındakı "…to continue to"
     mətnində **məhz bu yazı** görünür. Əgər domain forması lazımdırsa
     (daha texniki görünüş), həmin sahəyə `prelife.net` yazın — Google
     dəqiq elə göstərəcək. Brand olaraq `PreLife` tövsiyə olunur.
   - **User support email**: `hello@prelife.net` (siyahıda təklif
     olunursa). Google yalnız hesabınıza bağlı ünvanları göstərir —
     hello@ orada yoxdursa öz Gmail ünvanınızı seçin.
   - **App logo**: `https://prelife.net/brand/prelife-logo-512.png`
     faylını yüklə (browser-də aç → Yadda saxla) və buraya upload et.
     Fayl repo-da `public/brand/prelife-logo-512.png` kimi də yaşayır
     (qızıl çubuq + twinkle loqosunun 512×512 PNG renderi — Google-un
     kvadrat şərtinə tam uyğun, 120–1200px aralığında, ≤1MB).
     Logo hesab-seçimi və consent ekranlarında PreLife brendi kimi görünür.
   - **Application home page**: `https://prelife.net/en/welcome` —
     statik 200 səhifədir, login tələb etmir, footer-də privacy linki
     var. Kök `https://prelife.net` isə `/en`-ə 307 redirect edir, rəsmi
     "App Homepage" qaydası (13807376) isə homepage URL-ini statik tələb
     edir — ona görə dərin link üstünlük verilib.
   - **Application privacy policy**: `https://prelife.net/en/privacy` —
     Platformanın ayrıca Məxfilik siyasəti səhifəsi (az/en/ru, bu
     sənədin 2026-11-29 roundunda əlavə olundu; RU: `/ru/privacy`,
     AZ: `/az/privacy`).
   - **Application terms of service** (icmalı deyil, amma doldur):
     `https://prelife.net/en/terms`.
   - **Authorized domains**: `prelife.net`
2. Həmin səhifədə **Audience → External** olduqdan sonra **Publish to
   production**. Supabase yalnız `email` / `profile` / `openid` scope-larını
   istəyir — "sensitive" olmadığı üçün dərin təhlil/demo video tələb
   olunmur, AMMA publish qapısı **brand tamlığı + domen sahibliyinin
   doğrulanmasını** tələb edir (sahibin 2026-11-29 təcrübəsi — aşağıdakı
   4.1). "Testing" rejimində qalsanız yalnız əlavə etdiyiniz test
   userləri daxil ola bilər.
3. **APIs & Services → Credentials** → istifadə olunan OAuth client:
   - Authorized redirect URI: `https://zfoafweipekpuqsfsype.supabase.co/auth/v1/callback`
     (login onsuz da işləyirsə bu artıq düzgündür — dəyişməyin).
   - Authorized JavaScript origins server-side axın üçün lazım deyil.
4. **Supabase dashboard → Authentication → Providers → Google**: burada
   həmin Google Cloud layihəsindən alınmış **Client ID + Client Secret**
   durmalıdır (öz OAuth client-iniz). Supabase-in köhnə "managed" client-i
   istifadə olunarsa brendinq sizin əlinizdə olmur — "continue to …"
   sətri Supabase-ə aid qalır.
5. **Yayılma qeydi:** Google brendinqi keşləyir — dəyişiklik adətən
   dərhal, bəzən bir neçə saat sonra görünür. Yoxlamaq üçün
   gizli/incognito pəncərədən Google düyməsini basın.

Variant B-nin nəticəsi: *"Choose an account to continue to **PreLife**"* +
qızıl çubuq loqosu; consent ekranında prelife.net linki ilə brend təsdiqi.

### 4.1 Publish qapısı — prelife.net domen sahibliyinin doğrulanması

Publish cəhdində Google bu tapıntını qaytardı (rəsmi sənədlər:
https://support.google.com/cloud/answer/13464321 — Verification
requirements; https://support.google.com/cloud/answer/13807376 — App
Homepage):

> Issues found from the previous verification attempt:
> The website of your home page URL "https://prelife.net/en/welcome" is
> not registered to you. Verify ownership of your home page, then wait
> 24 hours before retrying to allow our systems to update.

Bu kodda/saytda problem DEYİL — sayt tərəfi tam hazırdır: `/en/welcome`
statik 200 (login tələb etmir), footer-də `/en/privacy` linki, `/en/privacy`
özü 200. Qalan yalnız **prelife.net domeninin Google Search Console-da
layihə hesabı tərəfindən doğrulanmasıdır**. 13464321: "An account listed
as a project owner or editor on your GCP account must verify ownership of
the authorized domain using Google Search Console."

**Addımlar (yalnız layihə sahibi edə bilər):**

1. **Search Console → domeni doğrula** — MÜTLƏQ console.cloud.google.com-da
   layihənin owner/editor-u olan EYNİ Google hesabı ilə (brauzerdə sağ
   yuxarıdakı profil avatarını yoxlayın; birdən çox Google hesabı açıqdırsa
   yanlış `authuser` ilə edilən doğrulama layihəyə "görünmür"):
   - https://search.google.com/search-console → **Add property** →
     **Domain** → `prelife.net` → Continue.
   - Google `google-site-verification=…` formatında TXT record göstərir —
     kopyalayın.
   - Domenin DNS panelində (registrar — Render üçün A/CNAME-ləri
     qoyduğunuz eyni panel): **TXT** record əlavə edin: Host/Name `@`
     (kök), Value `google-site-verification=…`, TTL default. Vacib:
     recordu doğrulamadan SONRA DA saxlayın — silinməməlidir.
   - Search Console-da **Verify** basın — DNS yayılmasından asılı olaraq
     dərhal və ya bir neçə saatda keçir; alınmasa sonra təkrar basın.
   - DNS panelə giriş çətindirsə alternativ: **URL prefix**
     (`https://prelife.net`) + **HTML file** metodu — Google-un verdiyi
     `google….html` faylını developer-ə göndərin, `public/`-a qoyulub
     push olunar, Render ~5 dəqiqəyə yayımlayar, sonra Verify. (Meta-tag
     metodu da eynilə mümkündür.)
2. **Domeni layihəyə qeyd edin**:
   https://console.cloud.google.com/apis/credentials/domainverification →
   **ADD DOMAIN** → `prelife.net`. Bundan sonra Branding səhifəsindəki
   **Authorized domains** siyahısında `prelife.net` dayanmalıdır.
3. **Branding sahələrini yoxlayın** (yuxarıdakı Variant B dəyərləri):
   home page `https://prelife.net/en/welcome`, privacy policy
   `https://prelife.net/en/privacy`, terms `https://prelife.net/en/terms`,
   App name `PreLife`, logo 512 PNG, user support email.
4. **Yenidən təqdim edin, mailə cavab verin, 24 saat gözləyin**:
   - 13807376 (Option 1): "Respond to the email you received to confirm
     that ownership has been verified" — Google-un verification mailinə
     qısa cavab yazın: domen Search Console-da doğrulanıb.
   - Səhv mesajının öz tələbi: "wait 24 hours before retrying" — 24
     saatdan sonra Audience səhifəsində
     (https://console.cloud.google.com/auth/audience) **Publish app**
     yenidən basın.
   - Hələ də "not registered" deyirsə: (a) domainverification səhifəsində
     prelife.net verified görünür? (b) TXT record DNS-də durur? (c) hər
     iki konsolda eyni hesabla girmisiniz? — sonra daha 24 saat gözləyin.
5. **Nəticə:** publish "In production" olduqdan sonra hesab-seçim ekranı
   "Choose an account to continue to **PreLife**" + qızıl logo göstərir
   (Google-un brend keşi səbəbiylə bəzən saatlarla gecikir).

## 5. Sandbox (dev) fərqi

`SUPABASE_EMU=1` rejimində eyni axınlar daxili emulyatordan keçir
(`/api/supa-emu/auth/v1/authorize` — qərar səhifəsi); preflight bu
rejimdə ölüdür. Production-da (`NODE_ENV=production` + real env) hər
çağırış yuxarıdakı cədvəldəki real Supabase API-lərinə gedir.

## 6. Dəyişiklik qaydası (auth-a toxunan hər iş üçün)

1. `mini-services/prelife-api/src/routes/auth.rs` + `src/supa.rs` —
   yalnız GoTrue API formalarını saxla (grant_type / admin/users).
2. Login forması (`src/components/AuthForm.tsx`) + `messages/*.json`
   (3 dil) — xəta kodları `authPage.errors.*` açarları ilə üst-üstə
   düşməlidir.
3. `bun run lint` (sandbox) + Render build (Rust compile qapısı —
   sandbox-da cargo yoxdur).
4. `/az/admin` əlaqə paneli + Google düyməsi yoxlaması.
