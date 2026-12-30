package app.milestones;

import android.util.AtomicFile;
import java.io.ByteArrayInputStream;
import java.io.ByteArrayOutputStream;
import java.io.DataInputStream;
import java.io.DataOutputStream;
import java.io.File;
import java.io.IOException;
import java.nio.charset.StandardCharsets;
import java.util.ArrayList;
import java.util.List;
import java.util.UUID;
import org.json.JSONArray;
import org.json.JSONObject;

/** One origin and its session, neither of them in a device backup. */
final class SessionStore {
    private final AtomicFile origin;
    private final AtomicFile providers;
    private final Sealed sealed;

    SessionStore(File directory) {
        origin = new AtomicFile(new File(directory, "server"));
        providers = new AtomicFile(new File(directory, "provider-accounts"));
        sealed = new Sealed(new File(directory, "session"), "milestones.reader");
    }

    Server server() throws IOException {
        if (!origin.getBaseFile().exists()) return null;
        return new Server(new String(origin.readFully(), StandardCharsets.UTF_8));
    }

    void select(Server server) throws Exception {
        clear();
        Sealed.write(origin, server.origin.getBytes(StandardCharsets.UTF_8));
    }

    static final class ProviderAccount {
        final String id;
        final String name;
        final String owner;

        ProviderAccount(String id, String name, String owner) {
            this.id = id;
            this.name = name;
            this.owner = owner;
        }

        String place() {
            return "oidc".equals(id) ? id : "oidc:" + id;
        }
    }

    private JSONObject providerAccounts() throws Exception {
        if (!providers.getBaseFile().exists()) return new JSONObject();
        return new JSONObject(new String(providers.readFully(), StandardCharsets.UTF_8));
    }

    List<ProviderAccount> providerAccounts(Server server) throws Exception {
        JSONArray rows = providerAccounts().optJSONArray(server.origin);
        List<ProviderAccount> accounts = new ArrayList<>();
        if (rows != null) {
            for (int i = 0; i < rows.length(); ++i) {
                JSONObject row = rows.getJSONObject(i);
                accounts.add(new ProviderAccount(row.getString("id"), row.getString("name"), row.getString("owner")));
            }
        }
        return accounts;
    }

    ProviderAccount selectProvider(Server server, JSONObject args) throws Exception {
        List<ProviderAccount> accounts = providerAccounts(server);
        if (args.has("account")) {
            if (args.has("name")) throw new Server.Failure("INVALID");
            String id = ReaderPlugin.text(args, "account", 36);
            for (ProviderAccount account : accounts) {
                if (account.id.equals(id)) return account;
            }
            throw new Server.Failure("STALE");
        }
        if (accounts.size() >= 20) throw new Server.Failure("PROVIDER_LIMIT");
        String name = args.has("name") ? ReaderPlugin.text(args, "name", 64).trim() : "";
        if (!name.isEmpty() && name.codePoints().anyMatch(Character::isISOControl))
            throw new Server.Failure("INVALID");
        if (!accounts.isEmpty() && name.isEmpty()) throw new Server.Failure("INVALID");
        if (accounts.stream().anyMatch(account -> account.name.equalsIgnoreCase(name)))
            throw new Server.Failure("PROVIDER_NAME");
        return new ProviderAccount(accounts.isEmpty() ? "oidc" : UUID.randomUUID().toString(),
                name.isEmpty() ? "First account" : name, null);
    }

    void checkProvider(Server server, ProviderAccount account, String owner) throws Exception {
        if (account.owner != null && !account.owner.equals(owner))
            throw new Server.Failure("PROVIDER_ACCOUNT");
        for (ProviderAccount other : providerAccounts(server)) {
            if (owner.equals(other.owner) && !account.id.equals(other.id))
                throw new Server.Failure("PROVIDER_ACCOUNT");
        }
    }

    void saveProvider(Server server, ProviderAccount account, String owner) throws Exception {
        if (account.owner != null) return;
        JSONObject all = providerAccounts();
        JSONArray rows = all.optJSONArray(server.origin);
        if (rows == null) rows = new JSONArray();
        rows.put(new JSONObject().put("id", account.id).put("name", account.name).put("owner", owner));
        all.put(server.origin, rows);
        Sealed.write(providers, all.toString().getBytes(StandardCharsets.UTF_8));
    }

    void clear() throws Exception {
        Backup.reset();
        sealed.clear();
    }

    void save(Session session) throws Exception {
        Backup.reset();
        sealed.write(session.origin, encode(session));
    }

    void saveExpiry(Session session) throws Exception {
        sealed.update(session.origin, encode(session));
    }

    private static byte[] encode(Session session) throws IOException {
        ByteArrayOutputStream buffer = new ByteArrayOutputStream();
        try (DataOutputStream data = new DataOutputStream(buffer)) {
            data.writeUTF(session.owner);
            data.writeLong(session.expires);
            data.writeUTF(session.token);
            data.writeUTF(session.login);
        }
        return buffer.toByteArray();
    }

    Session read(Server server) throws Exception {
        Session session = readStored(server);
        return session != null && !session.expired() ? session : null;
    }

    Session readStored(Server server) throws Exception {
        if (!sealed.exists()) return null;
        try (DataInputStream data = new DataInputStream(new ByteArrayInputStream(sealed.read(server.origin)))) {
            return new Session(server.origin, data.readUTF(), data.readLong(), data.readUTF(), data.readUTF());
        } catch (Exception unavailable) {
            clear();
            return null;
        }
    }
}
