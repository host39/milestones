package app.milestones;

import java.io.ByteArrayOutputStream;
import java.io.IOException;
import java.io.InputStream;
import java.io.OutputStream;
import java.net.URI;
import java.net.URL;
import java.nio.charset.StandardCharsets;
import java.util.Locale;
import java.util.UUID;
import java.util.concurrent.TimeUnit;
import javax.net.ssl.HttpsURLConnection;

/** The native client has no operation for caller-supplied paths, headers or methods. */
final class Server {
    enum Route {
        SETUP("/auth/setup", false, false),
        START("/auth/opaque/login/start", true, false),
        FINISH("/auth/opaque/login/finish", true, false),
        ME("/auth/me", false, true),
        LOGOUT("/auth/logout", true, true),
        PROJECTS("/v1/projects", false, true),
        TASKS("/v1/projects", false, true);

        final String path;
        final boolean post;
        final boolean authenticated;

        Route(String path, boolean post, boolean authenticated) {
            this.path = path;
            this.post = post;
            this.authenticated = authenticated;
        }
    }

    static final class Failure extends IOException {
        final String code;

        Failure(String code) {
            this.code = code;
        }
    }

    final String origin;

    Server(String input) throws Failure {
        try {
            URI uri = new URI(input).parseServerAuthority();
            String host = uri.getHost();
            int port = uri.getPort();
            if (input.length() > 512 || !"https".equalsIgnoreCase(uri.getScheme())
                    || host == null || uri.getRawUserInfo() != null || input.contains("%")
                    || port == 0 || port > 65535 || uri.getRawAuthority().endsWith(":")
                    || uri.getRawQuery() != null || uri.getRawFragment() != null
                    || !uri.getRawPath().matches("/?")) {
                throw new Failure("ORIGIN");
            }
            origin = "https://" + host.toLowerCase(Locale.ROOT)
                    + (port == -1 || port == 443 ? "" : ":" + port);
        } catch (java.net.URISyntaxException invalid) {
            throw new Failure("ORIGIN");
        }
    }

    URL url(Route route, String project, int offset) throws IOException {
        String path = route.path;
        if (route == Route.TASKS) {
            if (project == null || !UUID.fromString(project).toString().equals(project))
                throw new Failure("PROJECT");
            path += "/" + project + "/tasks";
        }
        if (route == Route.PROJECTS || route == Route.TASKS) {
            if (offset < 0) throw new Failure("PAGE");
            path += "?limit=20&offset=" + offset;
        }
        return URI.create(origin + "/api" + path).toURL();
    }

    String request(Route route, Session session, String body, String project, int offset)
            throws IOException {
        if (route.authenticated != (session != null) || route.post != (body != null))
            throw new Failure("INVALID");
        HttpsURLConnection http = (HttpsURLConnection) url(route, project, offset).openConnection();
        try {
            http.setInstanceFollowRedirects(false);
            http.setUseCaches(false);
            http.setConnectTimeout(8000);
            http.setReadTimeout(8000);
            http.setRequestProperty("Accept", "application/json");
            http.setRequestProperty("X-Request-ID", UUID.randomUUID().toString());
            if (session != null) {
                session.check(origin, session.owner);
                http.setRequestProperty("Authorization", "Bearer " + session.token);
            }
            if (body != null) {
                byte[] bytes = body.getBytes(StandardCharsets.UTF_8);
                http.setDoOutput(true);
                http.setRequestMethod("POST");
                http.setRequestProperty("Content-Type", "application/json");
                http.setFixedLengthStreamingMode(bytes.length);
                try (OutputStream output = http.getOutputStream()) {
                    output.write(bytes);
                }
            }
            int status = http.getResponseCode();
            if (status == 401 || status == 403)
                throw new Failure(session == null ? "CREDENTIALS" : "DENIED");
            if (route == Route.LOGOUT && status == 204) return "";
            if (route == Route.FINISH && status == 202) throw new Failure("MFA");
            if (status == 429) throw new Failure("RATE");
            if (status != 200 || route == Route.LOGOUT) throw new Failure("RESPONSE");
            if (session != null && route == Route.PROJECTS)
                session.check(origin, http.getHeaderField("X-Milestones-Owner"));
            boolean page = route == Route.PROJECTS || route == Route.TASKS;
            try (InputStream input = http.getInputStream()) {
                return read(input, page ? 2 * 1024 * 1024 : 32768);
            }
        } finally {
            http.disconnect();
        }
    }

    static String read(InputStream input, int limit) throws IOException {
        long start = System.nanoTime();
        ByteArrayOutputStream output = new ByteArrayOutputStream();
        byte[] buffer = new byte[8192];
        int count;
        while ((count = input.read(buffer)) != -1) {
            if (count > limit - output.size() || System.nanoTime() - start > TimeUnit.SECONDS.toNanos(10))
                throw new Failure("RESPONSE");
            output.write(buffer, 0, count);
        }
        return output.toString("UTF-8");
    }
}
