import java.io.FileNotFoundException;
import java.nio.file.Path;
import java.util.concurrent.atomic.AtomicReference;

class DocumentProviderJni {
    private static native boolean verify();

    private static void fail(Exception error) throws Exception {
        throw error;
    }

    // A plain closeable result set. Loading/error/info have the same keys and
    // value types as DocumentsContract cursor extras.
    public static final class Listing implements AutoCloseable {
        private final String state;
        private int closeCount;

        Listing(String state) { this.state = state; }

        private void checkStage(String stage) throws FileNotFoundException {
            if (state.contains(stage + " denied")) throw new SecurityException("private-provider-message");
            if (state.contains(stage + " missing")) throw new FileNotFoundException("private-provider-message");
            if (state.contains(stage + " invalid")) throw new IllegalStateException("private-provider-message");
        }

        public Object getExtras() throws FileNotFoundException {
            checkStage("extras");
            return this;
        }

        public boolean getBoolean(String key) { return key.equals("loading") && key.equals(state); }
        public String getString(String key) { return key.equals(state) ? "private-provider-message" : null; }

        public boolean moveToNext() throws FileNotFoundException {
            checkStage("read");
            return false;
        }

        public void close() throws FileNotFoundException {
            closeCount++;
            checkStage("close");
        }

        public int closeCount() { return closeCount; }
    }

    private static Object listing(String state) {
        return state.equals("null") ? null : new Listing(state);
    }

    public static void main(String[] args) {
        var library = Path.of(args[0], System.mapLibraryName("document_provider_jni"));
        System.load(library.toAbsolutePath().toString());
        var uncaught = new AtomicReference<Throwable>();
        Thread.setDefaultUncaughtExceptionHandler((thread, error) -> {
            error.printStackTrace();
            uncaught.set(error);
        });
        if (!verify() || uncaught.get() != null) {
            throw new AssertionError("JNI document provider recovery failed", uncaught.get());
        }
        System.out.println("JNI document provider recovery passed");
    }
}
