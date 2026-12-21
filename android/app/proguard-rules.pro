# R8 cannot see classes reached only from Rust through JNI FindClass:
# ndk-saf looks up these by their original binary name, so shrinking or
# renaming them makes file access die with ClassNotFoundException.
# Keep the whole (tiny) package, names and members included.
-keep class androidx.documentfile.** { *; }

# Keep all JNI native method names and declaring classes intact.
-keepclasseswithmembernames class * {
    native <methods>;
}

# The hub calls PlaybackService.update through JNI, by name, which R8 cannot
# see either.
-keep class ci.not.rune.PlaybackService {
    public static void update(...);
}

# Keep app entry points, services, and platform bridges intact under R8.
-keep class ci.not.rune.MainActivity { *; }
-keep class ci.not.rune.DocumentTreeRecovery { *; }
-keep class ci.not.rune.MediaPermissions { *; }
-keep class ci.not.rune.SystemVolume { *; }
-keep class ci.not.rune.SyncService { *; }
-keep class ci.not.rune.SyncForeground { *; }
-keep class ci.not.rune.PeerSyncNotification { *; }

# Optional Apple Music module (present only when included in settings.gradle).
-dontwarn ci.not.rune.applemusic.**
-keep class ci.not.rune.applemusic.AppleMusicHost { *; }
