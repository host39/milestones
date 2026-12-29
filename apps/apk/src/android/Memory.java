package app.milestones;

import java.io.File;
import java.io.FileInputStream;
import java.io.FileOutputStream;
import java.io.IOException;
import java.nio.charset.StandardCharsets;
import org.json.JSONObject;

/** RSAuth's non-secret memory, under the origin and sign-in name as the person used them. */
final class Memory {
    private static final int MAX_BYTES = 32768;
    private final File directory;

    Memory(File directory) {
        this.directory = directory;
    }

    private File file(String place) throws IOException {
        if (!place.matches("[A-Za-z0-9_-]{43}")) throw new IOException();
        return new File(directory, place);
    }

    synchronized String seen(String place) throws IOException {
        File file = file(place);
        if (!file.exists()) return null;
        try (FileInputStream input = new FileInputStream(file)) {
            return Server.read(input, MAX_BYTES);
        }
    }

    synchronized void see(String place, JSONObject seen) throws IOException {
        byte[] bytes = seen.toString().getBytes(StandardCharsets.UTF_8);
        if (bytes.length > MAX_BYTES && seen.has("sealedGroups")) {
            // Rotation can reread the groups. Keep the vault observation readable.
            seen.remove("sealedGroups");
            bytes = seen.toString().getBytes(StandardCharsets.UTF_8);
        }
        if (bytes.length > MAX_BYTES) throw new IOException();
        if (!directory.exists() && !directory.mkdirs()) throw new IOException();
        File file = file(place);
        File next = new File(directory, place + ".new");
        try (FileOutputStream output = new FileOutputStream(next)) {
            output.write(bytes);
            output.getFD().sync();
        }
        if (!next.renameTo(file)) throw new IOException();
    }

    /** The person confirmed that this device may follow the account after a start-over. */
    synchronized void forget(String place) throws IOException {
        File file = file(place);
        if (file.exists() && !file.delete()) throw new IOException();
    }
}
