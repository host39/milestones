package app.milestones;

import java.io.File;
import java.io.FileInputStream;
import java.io.FileOutputStream;
import java.io.IOException;

/** RSAuth's non-secret memory, under the origin and sign-in name as the person used them. */
final class Memory {
    static final int MAX_BYTES = 16 * 1024 * 1024;

    interface SyncDirectory {
        void sync(File directory) throws IOException;
    }

    private final File directory;
    private final SyncDirectory syncDirectory;

    Memory(File directory, SyncDirectory syncDirectory) {
        this.directory = directory;
        this.syncDirectory = syncDirectory;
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

    synchronized void see(String place, byte[] bytes) throws IOException {
        if (bytes.length > MAX_BYTES) throw new IOException();
        if (!directory.exists() && !directory.mkdir()) throw new IOException();
        File file = file(place);
        File next = new File(directory, place + ".new");
        try (FileOutputStream output = new FileOutputStream(next)) {
            output.write(bytes);
            output.getFD().sync();
        }
        if (!next.renameTo(file)) throw new IOException();
        syncDirectory.sync(directory);
        syncDirectory.sync(directory.getParentFile());
    }

    /** The person confirmed that this device may follow the account after a start-over. */
    synchronized void forget(String place) throws IOException {
        File file = file(place);
        if (file.exists()) {
            if (!file.delete()) throw new IOException();
            syncDirectory.sync(directory);
        }
    }
}
