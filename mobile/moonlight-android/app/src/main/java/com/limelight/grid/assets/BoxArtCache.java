package com.limelight.grid.assets;

import java.io.File;
import java.io.IOException;
import java.util.regex.Pattern;

/** Shared boundary for TV reads and local cache creation, lookup and eviction. */
public final class BoxArtCache {
    private static final Pattern HOST = Pattern.compile(
            "[0-9a-fA-F]{8}-(?:[0-9a-fA-F]{4}-){3}[0-9a-fA-F]{12}");

    private BoxArtCache() {}

    public static boolean validHost(String uuid) {
        return uuid != null && uuid.length() == 36 && HOST.matcher(uuid).matches();
    }

    // Android can alias the app data directory. Below the canonical cache root,
    // each component must keep its exact name and parent.
    private static File child(File parent, String name) throws IOException {
        File entry = new File(parent, name);
        if (!entry.equals(entry.getCanonicalFile())) {
            throw new IOException("Invalid poster cache entry");
        }
        return entry;
    }

    static File directory(File cache, String uuid) throws IOException {
        if (cache == null || !validHost(uuid)) throw new IOException("Invalid poster directory");
        return child(child(cache.getCanonicalFile(), "boxart"), uuid);
    }

    public static File file(File cache, String uuid, int id) throws IOException {
        return child(directory(cache, uuid), id + ".png");
    }

    public static boolean validId(String id) {
        if (id == null || id.length() > 11) return false;
        try {
            return Integer.toString(Integer.parseInt(id)).equals(id);
        } catch (NumberFormatException invalid) {
            return false;
        }
    }
}
