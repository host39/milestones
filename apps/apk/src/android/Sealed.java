package app.milestones;

import android.security.keystore.KeyGenParameterSpec;
import android.security.keystore.KeyProperties;
import android.util.AtomicFile;
import java.io.ByteArrayOutputStream;
import java.io.File;
import java.io.FileOutputStream;
import java.io.IOException;
import java.nio.charset.StandardCharsets;
import java.security.Key;
import java.security.KeyStore;
import javax.crypto.Cipher;
import javax.crypto.KeyGenerator;
import javax.crypto.spec.GCMParameterSpec;

/** One file sealed with its own key, which never leaves the Android Keystore. */
final class Sealed {
    private static final String PROVIDER = "AndroidKeyStore";
    private final AtomicFile file;
    private final String key;

    Sealed(File file, String key) {
        this.file = new AtomicFile(file);
        this.key = key;
    }

    private static KeyStore keys() throws Exception {
        KeyStore store = KeyStore.getInstance(PROVIDER);
        store.load(null);
        return store;
    }

    static void write(AtomicFile file, byte[] bytes) throws IOException {
        FileOutputStream output = file.startWrite();
        try {
            output.write(bytes);
            file.finishWrite(output);
        } catch (IOException error) {
            file.failWrite(output);
            throw error;
        }
    }

    boolean exists() {
        return file.getBaseFile().exists();
    }

    /** Only the same context opens it again. */
    void write(String context, byte[] plain) throws Exception {
        KeyGenerator generator = KeyGenerator.getInstance(KeyProperties.KEY_ALGORITHM_AES, PROVIDER);
        generator.init(new KeyGenParameterSpec.Builder(key,
                KeyProperties.PURPOSE_ENCRYPT | KeyProperties.PURPOSE_DECRYPT)
                .setBlockModes(KeyProperties.BLOCK_MODE_GCM)
                .setEncryptionPaddings(KeyProperties.ENCRYPTION_PADDING_NONE)
                .setKeySize(256)
                .build());
        write(context, plain, generator.generateKey());
    }

    /** Updates a previously sealed value without replacing its key before the file commits. */
    void update(String context, byte[] plain) throws Exception {
        write(context, plain, keys().getKey(key, null));
    }

    private void write(String context, byte[] plain, Key encryptionKey) throws Exception {
        Cipher cipher = Cipher.getInstance("AES/GCM/NoPadding");
        cipher.init(Cipher.ENCRYPT_MODE, encryptionKey);
        cipher.updateAAD(context.getBytes(StandardCharsets.UTF_8));
        ByteArrayOutputStream buffer = new ByteArrayOutputStream();
        buffer.write(cipher.getIV());
        buffer.write(cipher.doFinal(plain));
        write(file, buffer.toByteArray());
    }

    byte[] read(String context) throws Exception {
        byte[] bytes = file.readFully();
        Cipher cipher = Cipher.getInstance("AES/GCM/NoPadding");
        cipher.init(Cipher.DECRYPT_MODE, keys().getKey(key, null), new GCMParameterSpec(128, bytes, 0, 12));
        cipher.updateAAD(context.getBytes(StandardCharsets.UTF_8));
        return cipher.doFinal(bytes, 12, bytes.length - 12);
    }

    void clear() throws Exception {
        file.delete();
        KeyStore store = keys();
        if (store.containsAlias(key)) store.deleteEntry(key);
        if (exists()) throw new IOException();
    }
}
