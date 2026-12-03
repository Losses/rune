package ci.not.rune.testing.saflisting;

import android.database.Cursor;
import android.database.MatrixCursor;
import android.os.CancellationSignal;
import android.os.Environment;
import android.os.ParcelFileDescriptor;
import android.provider.DocumentsContract.Document;
import android.provider.DocumentsContract.Root;
import android.provider.DocumentsProvider;
import android.util.Log;
import java.io.File;
import java.io.FileNotFoundException;
import java.io.IOException;

public final class ListingProvider extends DocumentsProvider {
    private static final String ROOT = "test";
    private static final String TITLE = "Rune SAF Listing Test";
    private static final String[] ROOT_COLUMNS = {
        Root.COLUMN_ROOT_ID, Root.COLUMN_DOCUMENT_ID, Root.COLUMN_TITLE,
        Root.COLUMN_FLAGS, Root.COLUMN_MIME_TYPES
    };
    private static final String[] DOCUMENT_COLUMNS = {
        Document.COLUMN_DOCUMENT_ID, Document.COLUMN_DISPLAY_NAME, Document.COLUMN_MIME_TYPE,
        Document.COLUMN_FLAGS, Document.COLUMN_SIZE, Document.COLUMN_LAST_MODIFIED
    };

    private File fixtureDirectory() {
        return new File(Environment.getExternalStoragePublicDirectory(Environment.DIRECTORY_DOCUMENTS),
                "rune-saf-listing-fixture/library");
    }

    private File resolve(String id) throws FileNotFoundException {
        if (id.equals(ROOT)) {
            return fixtureDirectory();
        }
        if (!id.startsWith(ROOT + "/")) {
            throw new FileNotFoundException(id);
        }
        File resolved = fixtureDirectory();
        for (String segment : id.substring(ROOT.length() + 1).split("/", -1)) {
            if (segment.isEmpty() || segment.equals(".") || segment.equals("..")) {
                throw new FileNotFoundException(id);
            }
            resolved = new File(resolved, segment);
        }
        return resolved;
    }

    @Override
    public boolean onCreate() {
        return true;
    }

    @Override
    public Cursor queryRoots(String[] projection) {
        MatrixCursor roots = new MatrixCursor(projection == null ? ROOT_COLUMNS : projection);
        roots.newRow().add(Root.COLUMN_ROOT_ID, ROOT)
                .add(Root.COLUMN_DOCUMENT_ID, ROOT)
                .add(Root.COLUMN_TITLE, TITLE)
                .add(Root.COLUMN_FLAGS, Root.FLAG_LOCAL_ONLY
                        | Root.FLAG_SUPPORTS_CREATE | Root.FLAG_SUPPORTS_IS_CHILD)
                .add(Root.COLUMN_MIME_TYPES, "*/*");
        return roots;
    }

    private String mimeType(File file) {
        if (file.isDirectory()) {
            return Document.MIME_TYPE_DIR;
        }
        return file.getName().endsWith(".ogg") ? "audio/ogg" : "application/octet-stream";
    }

    private void addDocument(MatrixCursor cursor, String id, File file) {
        int flags = file.isDirectory() ? Document.FLAG_DIR_SUPPORTS_CREATE
                : Document.FLAG_SUPPORTS_WRITE;
        cursor.newRow().add(Document.COLUMN_DOCUMENT_ID, id)
                .add(Document.COLUMN_DISPLAY_NAME, id.equals(ROOT) ? TITLE : file.getName())
                .add(Document.COLUMN_MIME_TYPE, mimeType(file))
                .add(Document.COLUMN_FLAGS, flags)
                .add(Document.COLUMN_SIZE, file.length())
                .add(Document.COLUMN_LAST_MODIFIED, file.lastModified());
    }

    @Override
    public Cursor queryDocument(String id, String[] projection) throws FileNotFoundException {
        File file = resolve(id);
        if (!file.exists()) {
            throw new FileNotFoundException(id);
        }
        MatrixCursor cursor = new MatrixCursor(projection == null ? DOCUMENT_COLUMNS : projection);
        addDocument(cursor, id, file);
        return cursor;
    }

    @Override
    public Cursor queryChildDocuments(String id, String[] projection, String sortOrder)
            throws FileNotFoundException {
        // Keep the fault marker outside the granted tree so a normal listing never includes it.
        File fault = new File(fixtureDirectory().getParentFile(), "return-null");
        // Fail inside the tree so an empty album cannot look like an empty library.
        if (id.equals(ROOT + "/Album") && fault.isFile()) {
            Log.i("RuneSafListingTest", "Returning null cursor for fixture album");
            return null;
        }
        File[] children = resolve(id).listFiles();
        if (children == null) {
            throw new FileNotFoundException(id);
        }
        MatrixCursor cursor = new MatrixCursor(projection == null ? DOCUMENT_COLUMNS : projection);
        for (File child : children) {
            addDocument(cursor, id + "/" + child.getName(), child);
        }
        return cursor;
    }

    @Override
    public boolean isChildDocument(String parentId, String id) {
        return id.startsWith(parentId + "/");
    }

    @Override
    public String createDocument(String parentId, String mimeType, String name)
            throws FileNotFoundException {
        if (name.contains("/") || name.equals(".") || name.equals("..") || name.isEmpty()) {
            throw new FileNotFoundException(name);
        }
        File file = new File(resolve(parentId), name);
        try {
            boolean created = Document.MIME_TYPE_DIR.equals(mimeType)
                    ? file.mkdir() : file.createNewFile();
            if (!created) {
                throw new FileNotFoundException(name);
            }
        } catch (IOException error) {
            throw new FileNotFoundException(error.toString());
        }
        return parentId + "/" + name;
    }

    @Override
    public ParcelFileDescriptor openDocument(String id, String mode,
            CancellationSignal cancellation) throws FileNotFoundException {
        return ParcelFileDescriptor.open(resolve(id), ParcelFileDescriptor.parseMode(mode));
    }
}
