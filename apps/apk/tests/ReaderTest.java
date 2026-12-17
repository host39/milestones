package app.milestones;

import java.io.ByteArrayInputStream;
import java.io.InputStream;
import java.net.URL;
import java.net.URLStreamHandler;
import java.security.cert.Certificate;
import java.util.UUID;
import javax.net.ssl.HttpsURLConnection;

/** Plain JVM checks. A fake URL handler ensures the real request code never reaches a network. */
public final class ReaderTest {
    private static final String ORIGIN = "https://planner.example.com:8443";
    private static final String OWNER = UUID.randomUUID().toString();
    private static final String TOKEN = "0123456789abcdefghijklmnopqrstuvwxyz-A_Z123";
    private static int status = 200;
    private static String owner = OWNER;
    private static Fake connection;

    private static final class Fake extends HttpsURLConnection {
        Fake(URL url) { super(url); }
        public void connect() {}
        public void disconnect() {}
        public boolean usingProxy() { return false; }
        public String getCipherSuite() { throw new AssertionError(); }
        public Certificate[] getLocalCertificates() { throw new AssertionError(); }
        public Certificate[] getServerCertificates() { throw new AssertionError(); }
        public String getHeaderField(String key) {
            assert key.equals("X-Milestones-Owner");
            return owner;
        }
        public InputStream getInputStream() {
            assert status == 200;
            return new ByteArrayInputStream(new byte[]{'{', '}'});
        }
        public int getResponseCode() { return status; }
    }

    private interface Attempt { void run() throws Exception; }

    private static void rejects(Attempt action) throws Exception {
        try {
            action.run();
            throw new AssertionError("accepted invalid request");
        } catch (Server.Failure | IllegalArgumentException expected) {
            assert !expected.toString().contains(TOKEN);
        }
    }

    public static void main(String[] args) throws Exception {
        if (!ReaderTest.class.desiredAssertionStatus()) throw new AssertionError("Run with -ea");
        URL.setURLStreamHandlerFactory(protocol -> !"https".equals(protocol) ? null : new URLStreamHandler() {
            protected Fake openConnection(URL url) { return connection = new Fake(url); }
        });
        Server server = new Server("https://Planner.example.com:8443/");
        assert server.origin.equals(ORIGIN);
        assert new Server("https://[::1]:443").origin.equals("https://[::1]");
        for (String invalid : new String[]{"", "http://host", "https://user@host", "https://host:0",
                "https://host:", "https://host:65536", "https://host?", "https://host#",
                "https://host/path", "https://host//", "https://host\\@remote", "https://host%2fother",
                "https://host\r\nHeader:true", "file:///data", "https://host/../"}) {
            rejects(() -> new Server(invalid));
        }
        String id = UUID.randomUUID().toString();
        assert server.url(Server.Route.TASKS, id, 20).toString()
                .equals(ORIGIN + "/api/v1/projects/" + id + "/tasks?limit=20&offset=20");
        rejects(() -> server.url(Server.Route.TASKS, "../auth/me?x", 0));
        rejects(() -> server.url(Server.Route.PROJECTS, null, -1));
        rejects(() -> Server.read(new ByteArrayInputStream(new byte[11]), 10));
        assert Server.read(new ByteArrayInputStream(new byte[10]), 10).length() == 10;
        assert Session.expiry("2027-01-01T00:00:00.654321Z") == 1798761600000L;
        Session session = new Session(ORIGIN, OWNER, Long.MAX_VALUE, TOKEN);
        rejects(() -> new Session(ORIGIN, OWNER, 1, TOKEN).check(ORIGIN, OWNER));
        rejects(() -> session.check("https://other.example.com", OWNER));
        rejects(() -> session.check(ORIGIN, id));
        rejects(() -> session.display("Bearer " + TOKEN));
        assert !session.toString().contains(TOKEN);
        rejects(() -> server.request(Server.Route.SETUP, session, null, null, 0));
        rejects(() -> server.request(Server.Route.ME, null, null, null, 0));
        rejects(() -> server.request(Server.Route.ME, session, "{}", null, 0));
        server.request(Server.Route.SETUP, null, null, null, 0);
        assert connection.getRequestProperty("Authorization") == null;
        for (Server.Route route : new Server.Route[]{Server.Route.ME, Server.Route.PROJECTS, Server.Route.TASKS}) {
            assert server.request(route, session, null, id, 0).equals("{}");
            assert !connection.getInstanceFollowRedirects() && !connection.getUseCaches();
            assert connection.getRequestProperty("Authorization").equals("Bearer " + TOKEN);
            assert !connection.getURL().toString().contains(TOKEN);
        }
        owner = id;
        rejects(() -> server.request(Server.Route.PROJECTS, session, null, null, 0));
        owner = null;
        rejects(() -> server.request(Server.Route.PROJECTS, session, null, null, 0));
        for (int failure : new int[]{301, 302, 307, 308, 401, 403, 429, 500}) {
            status = failure;
            rejects(() -> server.request(Server.Route.ME, session, null, null, 0));
        }
    }
}
