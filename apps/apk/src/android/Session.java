package app.milestones;

import java.text.ParseException;
import java.text.SimpleDateFormat;
import java.util.Locale;
import java.util.TimeZone;
import java.util.UUID;

/** Only projected display fields can leave the native reader. */
final class Session {
    final String origin;
    final String owner;
    final long expires;
    final String token;
    /** The name used to sign in, or the name of the sign-in method. */
    final String login;
    /** Answers for the account's data. */
    final Server.Device device;

    Session(String origin, String owner, long expires, String token) throws Server.Failure {
        this(origin, owner, expires, token, "", null);
    }

    Session(String origin, String owner, long expires, String token, String login)
            throws Server.Failure {
        this(origin, owner, expires, token, login, null);
    }

    private Session(String origin, String owner, long expires, String token, String login, Server.Device device)
            throws Server.Failure {
        if (!UUID.fromString(owner).toString().equals(owner) || !token.matches("[A-Za-z0-9_-]{43}"))
            throw new Server.Failure("DENIED");
        this.origin = origin;
        this.owner = owner;
        this.expires = expires;
        this.token = token;
        this.login = login;
        this.device = device;
    }

    Session with(Server.Device device) throws Server.Failure {
        return new Session(origin, owner, expires, token, login, device);
    }

    Session renewed(long expiry) throws Server.Failure {
        Session refreshed = new Session(origin, owner, expiry, token, login, device);
        refreshed.check(origin, owner);
        return refreshed;
    }

    boolean expired() {
        return expires <= System.currentTimeMillis();
    }

    // RSAuth serializes UTC timestamps. Round down to seconds on Android API 24+.
    static long expiry(String value) throws ParseException {
        if (!value.matches("[0-9]{4}-[0-9]{2}-[0-9]{2}T[0-9]{2}:[0-9]{2}:[0-9]{2}(\\.[0-9]{1,9})?Z"))
            throw new ParseException("Invalid expiry", 0);
        SimpleDateFormat utc = new SimpleDateFormat("yyyy-MM-dd'T'HH:mm:ss", Locale.ROOT);
        utc.setTimeZone(TimeZone.getTimeZone("UTC"));
        utc.setLenient(false);
        return utc.parse(value.substring(0, 19)).getTime();
    }

    void check(String server, String user) throws Server.Failure {
        if (!origin.equals(server) || !owner.equals(user) || expired())
            throw new Server.Failure("DENIED");
    }

    String display(String value) throws Server.Failure {
        if (value.contains(token)) throw new Server.Failure("DENIED");
        return value;
    }
}
