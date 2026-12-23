package app.milestones;

import java.io.DataInputStream;
import java.io.DataOutputStream;
import java.io.File;
import java.io.FileInputStream;
import java.io.FileOutputStream;
import java.io.IOException;
import java.util.ArrayList;
import java.util.HashSet;
import java.util.List;
import java.util.Locale;
import java.util.Set;

/**
 * The encrypted accounts that this phone has seen, also after signing out. A server that says later
 * that one of them is not encrypted, or that its name belongs to another account, gets nothing
 * readable until the person confirms it. Nothing in it is secret.
 */
final class Memory {
    private static final class Entry {
        final String origin;
        final String owner;
        final String name;
        /** What the engine wants to know at the next start, or an empty text. */
        final String seen;

        Entry(String origin, String owner, String name, String seen) {
            this.origin = origin;
            this.owner = owner;
            this.name = name;
            this.seen = seen;
        }

        boolean of(String origin, String owner) {
            return this.origin.equals(origin) && this.owner.equals(owner);
        }
    }

    private final File file;

    Memory(File file) {
        this.file = file;
    }

    static String name(String typed) {
        return typed.trim().toLowerCase(Locale.ROOT);
    }

    private List<Entry> read() throws IOException {
        List<Entry> entries = new ArrayList<>();
        if (!file.exists()) return entries;
        try (DataInputStream input = new DataInputStream(new FileInputStream(file))) {
            for (int count = input.readInt(); count > 0; count--)
                entries.add(new Entry(input.readUTF(), input.readUTF(), input.readUTF(), input.readUTF()));
        }
        return entries;
    }

    private void write(List<Entry> entries) throws IOException {
        File next = new File(file.getPath() + ".new");
        try (FileOutputStream output = new FileOutputStream(next);
                DataOutputStream data = new DataOutputStream(output)) {
            data.writeInt(entries.size());
            for (Entry entry : entries) {
                data.writeUTF(entry.origin);
                data.writeUTF(entry.owner);
                data.writeUTF(entry.name);
                data.writeUTF(entry.seen);
            }
            output.getFD().sync();
        }
        if (!next.renameTo(file)) throw new IOException();
    }

    private static Entry find(List<Entry> entries, String origin, String owner) {
        for (Entry entry : entries) if (entry.of(origin, owner)) return entry;
        return null;
    }

    synchronized boolean knows(String origin, String owner) throws IOException {
        return find(read(), origin, owner) != null;
    }

    /** What was seen of the account, or null. */
    synchronized String seen(String origin, String owner) throws IOException {
        Entry entry = find(read(), origin, owner);
        return entry == null || entry.seen.isEmpty() ? null : entry.seen;
    }

    /** The server says whose names these are, and could give an encrypted account another ID. */
    synchronized void meet(String origin, String owner, Set<String> names) throws IOException {
        List<Entry> entries = read();
        if (find(entries, origin, owner) != null) return;
        for (Entry entry : entries) {
            if (!entry.origin.equals(origin) || !names.contains(entry.name)) continue;
            entries.add(new Entry(origin, owner, entry.name, ""));
            write(entries);
            return;
        }
    }

    /** The first name stays, because it is the one that the person typed. */
    synchronized void remember(String origin, String owner, String name) throws IOException {
        List<Entry> entries = read();
        if (find(entries, origin, owner) != null) return;
        entries.add(new Entry(origin, owner, name, ""));
        write(entries);
    }

    /** An empty text forgets what was seen, only when the person says that a backup was restored. */
    synchronized void see(String origin, String owner, String seen) throws IOException {
        List<Entry> entries = read();
        Entry entry = find(entries, origin, owner);
        if (entry == null) throw new IOException();
        if (entry.seen.equals(seen)) return;
        entries.set(entries.indexOf(entry), new Entry(origin, owner, entry.name, seen));
        write(entries);
    }

    /** Only when the person says that encryption is off. */
    synchronized void forget(String origin, String owner) throws IOException {
        List<Entry> entries = read();
        Set<String> names = new HashSet<>();
        for (Entry entry : entries) if (entry.of(origin, owner)) names.add(entry.name);
        if (entries.removeIf(entry -> entry.origin.equals(origin) && names.contains(entry.name)))
            write(entries);
    }
}
