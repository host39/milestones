package app.milestones;

import android.app.Activity;
import android.content.Intent;
import android.net.Uri;
import android.os.SystemClock;
import android.util.Base64;
import app.tauri.plugin.Invoke;
import java.io.IOException;
import java.net.URI;
import java.nio.charset.StandardCharsets;
import java.security.MessageDigest;
import java.security.SecureRandom;
import java.util.List;
import javax.net.ssl.HttpsURLConnection;
import net.openid.appauth.AppAuthConfiguration;
import net.openid.appauth.AuthorizationRequest;
import net.openid.appauth.AuthorizationResponse;
import net.openid.appauth.AuthorizationService;
import net.openid.appauth.AuthorizationServiceConfiguration;
import net.openid.appauth.ResponseTypeValues;
import org.json.JSONObject;

/** One native authorization-code flow for the currently selected server. */
final class OidcLogin {
    static final long LIFETIME = 10 * 60 * 1000;
    private static final String CALLBACK = "/auth/android/callback";
    // Both activities run on the main thread. The receiver accepts only the live request.
    private static OidcLogin browserLogin;
    final Invoke invoke;
    final Server server;
    final SessionStore.ProviderAccount account;
    private final String issuer;
    private final Server authority;
    private final String client;
    private final long started = SystemClock.elapsedRealtime();
    private final AuthorizationService service;
    private final String nonce;
    private AuthorizationRequest request;
    private boolean exchanged;

    OidcLogin(Invoke invoke, Server server, Activity activity, JSONObject oidc, SessionStore.ProviderAccount account)
            throws Exception {
        this.invoke = invoke;
        this.server = server;
        this.account = account;
        issuer = ReaderPlugin.text(oidc, "issuer", 512);
        authority = authority(issuer);
        if (new URI(issuer).getRawQuery() != null) throw new Server.Failure("OIDC");
        client = ReaderPlugin.text(oidc, "clientId", 256);
        byte[] random = new byte[32];
        new SecureRandom().nextBytes(random);
        nonce = base64url(random);
        service = new AuthorizationService(activity, new AppAuthConfiguration.Builder()
                .setConnectionBuilder(this::connection).build());
    }

    void discover(AuthorizationServiceConfiguration.RetrieveConfigurationCallback callback) {
        AuthorizationServiceConfiguration.fetchFromIssuer(Uri.parse(issuer), callback, this::connection);
    }

    Intent browser(AuthorizationServiceConfiguration configuration) throws Exception {
        if (configuration == null || configuration.discoveryDoc == null
                || !issuer.equals(configuration.discoveryDoc.getIssuer())) {
            throw new Server.Failure("OIDC");
        }
        endpoint(configuration.authorizationEndpoint);
        endpoint(configuration.tokenEndpoint);
        request = new AuthorizationRequest.Builder(configuration, client, ResponseTypeValues.CODE,
                Uri.parse(server.origin + CALLBACK)).setScope("openid profile email")
                .setPrompt("login").setNonce(bound(nonce)).build();
        if (!"S256".equals(request.codeVerifierChallengeMethod)) throw new Server.Failure("OIDC");
        Intent intent = service.getAuthorizationRequestIntent(request);
        browserLogin = this;
        return intent;
    }

    void exchange(Intent data, AuthorizationService.TokenResponseCallback callback) throws Exception {
        String code = redirectCode(data == null ? null : data.getData());
        AuthorizationResponse response = AuthorizationResponse.fromIntent(data);
        if (response == null || !request.state.equals(response.state)
                || !code.equals(response.authorizationCode)) {
            throw new Server.Failure("OIDC");
        }
        exchanged = true;
        // AppAuth uses the original HTTPS redirect and pins the code exchange to its verifier.
        service.performTokenRequest(response.createTokenExchangeRequest(), callback);
    }

    static boolean receives(Uri redirect) {
        OidcLogin login = browserLogin;
        if (login == null) return false;
        try {
            login.redirectCode(redirect);
            return true;
        } catch (Server.Failure invalid) {
            return false;
        }
    }

    private String redirectCode(Uri redirect) throws Server.Failure {
        if (exchanged || expired() || request == null || redirect == null
                || !redirect.isHierarchical() || !"app.milestones".equals(redirect.getScheme())
                || redirect.getEncodedAuthority() != null || redirect.getEncodedFragment() != null
                || !"/oauth2redirect".equals(redirect.getEncodedPath())
                || redirect.getEncodedQuery() == null || redirect.getEncodedQuery().length() > 16384) {
            throw new Server.Failure("OIDC");
        }
        List<String> issuers = redirect.getQueryParameters("iss");
        List<String> states = redirect.getQueryParameters("state");
        List<String> codes = redirect.getQueryParameters("code");
        if ((!issuers.isEmpty() && (issuers.size() != 1 || !issuer.equals(issuers.get(0))))
                || states.size() != 1 || !request.state.equals(states.get(0))
                || codes.size() != 1 || !codes.get(0).matches("[!-~]{1,4096}")
                || !redirect.getQueryParameterNames().stream()
                        .allMatch(name -> "code".equals(name) || "state".equals(name) || "iss".equals(name))) {
            throw new Server.Failure("OIDC");
        }
        return codes.get(0);
    }

    String sessionBody(String idToken) throws Exception {
        if (expired() || idToken == null || !idToken.matches("[a-zA-Z0-9._-]{1,16384}"))
            throw new Server.Failure("OIDC");
        return new JSONObject().put("idToken", idToken).put("nonce", nonce).toString();
    }

    /** What RSAuth expects in a token that was asked for at this server. */
    private String bound(String value) throws Exception {
        byte[] text = (server.origin + "\n" + value).getBytes(StandardCharsets.UTF_8);
        return base64url(MessageDigest.getInstance("SHA-256").digest(text));
    }

    private static String base64url(byte[] bytes) {
        return Base64.encodeToString(bytes, Base64.URL_SAFE | Base64.NO_PADDING | Base64.NO_WRAP);
    }

    boolean expired() {
        return SystemClock.elapsedRealtime() - started >= LIFETIME;
    }

    void close() {
        if (browserLogin == this) browserLogin = null;
        service.dispose();
    }

    private void endpoint(Uri address) throws IOException {
        if (address == null || !authority.origin.equals(authority(address.toString()).origin))
            throw new Server.Failure("OIDC");
    }

    private HttpsURLConnection connection(Uri address) throws IOException {
        endpoint(address);
        HttpsURLConnection connection = (HttpsURLConnection) URI.create(address.toString())
                .toURL().openConnection();
        connection.setConnectTimeout(15_000);
        connection.setReadTimeout(15_000);
        connection.setInstanceFollowRedirects(false);
        connection.setUseCaches(false);
        return connection;
    }

    private static Server authority(String address) throws IOException {
        try {
            URI uri = URI.create(address).parseServerAuthority();
            if (!"https".equals(uri.getScheme()) || uri.getRawAuthority() == null
                    || uri.getRawFragment() != null) throw new Server.Failure("OIDC");
            return new Server("https://" + uri.getRawAuthority());
        } catch (IllegalArgumentException | java.net.URISyntaxException invalid) {
            throw new Server.Failure("OIDC");
        }
    }
}
