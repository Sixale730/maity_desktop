/**
 * Parsers puros de las URLs de deep link de autenticación que recibe el desktop:
 *
 *   maity://auth/callback?code=…                       ← OAuth social, flujo PKCE (el actual:
 *                                                        `flowType: 'pkce'` en lib/supabase.ts)
 *   maity://auth/callback?error=…&error_description=…  ← el provider rechazó / el usuario canceló
 *   maity://auth/confirm?token_hash=…&type=signup      ← verificación de email
 *
 * Viven fuera de AuthContext porque ahí no son testeables como unidad. No usan `new URL()`:
 * los esquemas custom no garantizan parseo de `searchParams`/`hash` en todos los webviews.
 */

/** Query params de una URL de deep link (lo que hay entre `?` y `#`, o hasta el final). */
export function extractQueryParams(url: string): URLSearchParams {
  const queryIndex = url.indexOf('?')
  if (queryIndex === -1) return new URLSearchParams()
  const hashIndex = url.indexOf('#')
  if (hashIndex !== -1 && hashIndex < queryIndex) return new URLSearchParams()
  const end = hashIndex > queryIndex ? hashIndex : url.length
  return new URLSearchParams(url.substring(queryIndex + 1, end))
}

/** Match the exact route before dispatching OAuth or email confirmation. */
export function isAuthDeepLink(url: string): boolean {
  return /^maity:\/\/auth\/(?:callback|confirm)(?:[?#]|$)/.test(url)
}

/** `code` PKCE del query (`maity://auth/callback?code=…`). `null` si no viene o está vacío. */
export function extractAuthCode(url: string): string | null {
  try {
    const codes = extractQueryParams(url).getAll('code')
    return codes.length === 1 && codes[0].trim() ? codes[0] : null
  } catch {
    return null
  }
}

/**
 * Error que Supabase/el provider devuelven en el query del redirect
 * (`?error=access_denied&error_description=…`). `null` si no hay `error`.
 */
export function extractAuthError(url: string): { error: string; description: string | null } | null {
  try {
    const params = extractQueryParams(url)
    const error = params.get('error')
    if (!error) return null
    const description = params.get('error_description')
    return { error, description: description ? description : null }
  } catch {
    return null
  }
}
