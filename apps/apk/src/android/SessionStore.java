package app.milestones;

import android.security.keystore.KeyGenParameterSpec;
import android.security.keystore.KeyProperties;
import android.util.AtomicFile;
import java.io.ByteArrayInputStream;
import java.io.ByteArrayOutputStream;
import java.io.DataInputStream;
import java.io.DataOutputStream;
import java.io.File;
import java.io.FileOutputStream;
import java.io.IOException;
import java.nio.charset.StandardCharsets;
import java.security.KeyStore;
import javax.crypto.Cipher;
import javax.crypto.KeyGenerator;
import javax.crypto.spec.GCMParameterSpec;

/** One origin, one non-exportable Android Keystore key, no backed-up session data. */
final class SessionStore {
    private static final String KEY = "milestones.reader";
    private static final String PROVIDER = "AndroidKeyStore";
    private final AtomicFile origin;
    private final AtomicFile sealed;

    SessionStore(File directory) {
        origin = new AtomicFile(new File(directory, "server"));
        sealed = new AtomicFile(new File(directory, "session"));
    }

    private static KeyStore keys() throws Exception {
        KeyStore store = KeyStore.getInstance(PROVIDER);
        store.load(null);
        return store;
    }

    private static void write(AtomicFile file, byte[] bytes) throws IOException {
        FileOutputStream output = file.startWrite();
        try {
            output.write(bytes);
            file.finishWrite(output);
        } catch (IOException error) {
            file.failWrite(output);
            throw error;
        }
    }

    Server server() throws IOException {
        if (!origin.getBaseFile().exists()) return null;
        return new Server(new String(origin.readFully(), StandardCharsets.UTF_8));
    }

    void select(Server server) throws Exception {
        clear();
        write(origin, server.origin.getBytes(StandardCharsets.UTF_8));
    }

    void clear() throws Exception {
        Backup.reset();
        sealed.delete();
        KeyStore store = keys();
        if (store.containsAlias(KEY)) store.deleteEntry(KEY);
        if (sealed.getBaseFile().exists()) throw new IOException();
    }

    void save(Session session) throws Exception {
        Backup.reset();
        KeyGenerator generator = KeyGenerator.getInstance(KeyProperties.KEY_ALGORITHM_AES, PROVIDER);
        generator.init(new KeyGenParameterSpec.Builder(KEY,
                KeyProperties.PURPOSE_ENCRYPT | KeyProperties.PURPOSE_DECRYPT)
                .setBlockModes(KeyProperties.BLOCK_MODE_GCM)
                .setEncryptionPaddings(KeyProperties.ENCRYPTION_PADDING_NONE)
                .setKeySize(256)
                .build());
        Cipher cipher = Cipher.getInstance("AES/GCM/NoPadding");
        cipher.init(Cipher.ENCRYPT_MODE, generator.generateKey());
        cipher.updateAAD(session.origin.getBytes(StandardCharsets.UTF_8));
        ByteArrayOutputStream buffer = new ByteArrayOutputStream();
        try (DataOutputStream data = new DataOutputStream(buffer)) {
            data.writeUTF(session.owner);
            data.writeLong(session.expires);
            data.writeUTF(session.token);
        }
        byte[] ciphertext = cipher.doFinal(buffer.toByteArray());
        buffer.reset();
        buffer.write(cipher.getIV());
        buffer.write(ciphertext);
        write(sealed, buffer.toByteArray());
    }

    Session read(Server server) throws Exception {
        if (!sealed.getBaseFile().exists()) return null;
        try {
            byte[] bytes = sealed.readFully();
            Cipher cipher = Cipher.getInstance("AES/GCM/NoPadding");
            cipher.init(Cipher.DECRYPT_MODE, keys().getKey(KEY, null), new GCMParameterSpec(128, bytes, 0, 12));
            cipher.updateAAD(server.origin.getBytes(StandardCharsets.UTF_8));
            byte[] plain = cipher.doFinal(bytes, 12, bytes.length - 12);
            try (DataInputStream data = new DataInputStream(new ByteArrayInputStream(plain))) {
                Session session = new Session(server.origin, data.readUTF(), data.readLong(), data.readUTF());
                session.check(server.origin, session.owner);
                return session;
            }
        } catch (Exception unavailable) {
            clear();
            return null;
        }
    }
}
