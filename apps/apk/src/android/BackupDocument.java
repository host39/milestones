package app.milestones;

import android.content.ContentResolver;
import android.net.Uri;
import android.os.CancellationSignal;
import android.os.ParcelFileDescriptor;
import java.io.File;
import java.io.IOException;
import java.io.InputStream;
import java.io.OutputStream;

/** The picker grants one document. Only this transfer holds its descriptor. */
final class BackupDocument {
    private final CancellationSignal signal = new CancellationSignal();
    private final ContentResolver resolver;
    private final Uri uri;
    private volatile ParcelFileDescriptor descriptor;

    BackupDocument(ContentResolver resolver, Uri uri) {
        this.resolver = resolver;
        this.uri = uri;
    }

    void cancel() {
        signal.cancel();
        ParcelFileDescriptor file = descriptor;
        if (file == null) return;
        try {
            file.closeWithError("Transfer interrupted");
        } catch (IOException ignored) {
            // The worker may already have closed it.
        }
    }

    private ParcelFileDescriptor open(String mode) throws IOException {
        descriptor = resolver.openFileDescriptor(uri, mode, signal);
        if (descriptor == null) throw new IOException();
        if (signal.isCanceled()) {
            descriptor.closeWithError("Transfer interrupted");
            throw new IOException();
        }
        return descriptor;
    }

    InputStream read() throws IOException {
        return new ParcelFileDescriptor.AutoCloseInputStream(open("r"));
    }

    void write(Backup.Download download) throws IOException {
        ParcelFileDescriptor file = open("wt");
        try (OutputStream output = new ParcelFileDescriptor.AutoCloseOutputStream(file)) {
            try {
                download.copy(output);
                output.flush();
            } catch (IOException failed) {
                // Notify providers that support reliable pipes. Never delete a selected URI.
                file.closeWithError("Download incomplete");
                throw failed;
            }
        }
    }
    /** The staging file is unlinked before any archive data is written. */
    static final class Archive implements Backup.Archive {
        final ParcelFileDescriptor file;

        Archive(ParcelFileDescriptor file) {
            this.file = file;
        }

        public InputStream read() throws IOException {
            ParcelFileDescriptor duplicate = ParcelFileDescriptor.dup(file.getFileDescriptor());
            ParcelFileDescriptor.AutoCloseInputStream input = new ParcelFileDescriptor.AutoCloseInputStream(duplicate);
            try {
                input.getChannel().position(0);
                return input;
            } catch (IOException failed) {
                input.close();
                throw failed;
            }
        }

        public OutputStream write() throws IOException {
            return new ParcelFileDescriptor.AutoCloseOutputStream(ParcelFileDescriptor.dup(file.getFileDescriptor()));
        }

        public long size() {
            return file.getStatSize();
        }

        public void close() throws IOException {
            file.close();
        }
    }

    static Archive scratch(File directory) throws IOException {
        File path = File.createTempFile("backup", null, directory);
        ParcelFileDescriptor file = null;
        try {
            file = ParcelFileDescriptor.open(path, ParcelFileDescriptor.MODE_READ_WRITE);
        } finally {
            if (!path.delete()) {
                if (file != null) file.close();
                throw new IOException("Could not unlink backup scratch file");
            }
        }
        return new Archive(file);
    }
}
