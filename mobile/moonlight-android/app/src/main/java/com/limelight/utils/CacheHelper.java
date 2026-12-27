package com.limelight.utils;

import java.io.BufferedInputStream;
import java.io.BufferedOutputStream;
import java.io.File;
import java.io.FileInputStream;
import java.io.FileNotFoundException;
import java.io.FileOutputStream;
import java.io.IOException;
import java.io.InputStream;
import java.io.InputStreamReader;
import java.io.OutputStream;
import java.io.Reader;
import java.nio.charset.StandardCharsets;

public class CacheHelper {
    public static File openPath(boolean createPath, File root, String... path) {
        if (root == null || path == null || path.length == 0) {
            throw new SecurityException("Missing cache path");
        }
        try {
            // Android may alias the root. Each child must keep its exact name
            // and parent, including entries under different hosts in one cache.
            File file = root.getCanonicalFile();
            for (String name : path) {
                if (name == null || name.isEmpty() || ".".equals(name) || "..".equals(name)
                        || name.indexOf('/') >= 0 || name.indexOf('\\') >= 0 || name.indexOf('\0') >= 0) {
                    throw new SecurityException("Invalid cache entry");
                }
                file = new File(file, name);
                if (!file.equals(file.getCanonicalFile())) {
                    throw new SecurityException("Invalid cache entry");
                }
            }
            if (createPath) {
                File parent = file.getParentFile();
                if (parent == null || (!parent.isDirectory() && !parent.mkdirs() && !parent.isDirectory())) {
                    throw new IOException("Cannot create cache directory");
                }
            }
            return file;
        } catch (IOException failure) {
            throw new SecurityException("Cannot resolve cache path", failure);
        }
    }

    // The application list is optional. Let readers and pollers handle invalid
    // host identifiers as a cache miss without interrupting a live connection.
    private static File cacheFile(boolean createPath, File root, String... path) throws FileNotFoundException {
        try {
            return openPath(createPath, root, path);
        } catch (SecurityException rejected) {
            throw new FileNotFoundException("Cache entry unavailable");
        }
    }

    public static long getFileSize(File root, String... path) {
        return openPath(false, root, path).length();
    }

    public static boolean deleteCacheFile(File root, String... path) {
        return openPath(false, root, path).delete();
    }

    public static boolean cacheFileExists(File root, String... path) {
        return openPath(false, root, path).exists();
    }

    public static InputStream openCacheFileForInput(File root, String... path) throws FileNotFoundException {
        return new BufferedInputStream(new FileInputStream(cacheFile(false, root, path)));
    }

    public static OutputStream openCacheFileForOutput(File root, String... path) throws FileNotFoundException {
        return new BufferedOutputStream(new FileOutputStream(cacheFile(true, root, path)));
    }

    public static void writeInputStreamToOutputStream(InputStream in, OutputStream out, long maxLength) throws IOException {
        byte[] buf = new byte[4096];
        int bytesRead;

        while ((bytesRead = in.read(buf)) != -1) {
            maxLength -= bytesRead;
            if (maxLength <= 0) {
                throw new IOException("Stream exceeded max size");
            }
            out.write(buf, 0, bytesRead);
        }
    }

    public static String readInputStreamToString(InputStream in) throws IOException {
        if (in == null) {
            return "";
        }
        try (InputStream autoCloseIn = in;
             Reader r = new InputStreamReader(autoCloseIn, StandardCharsets.UTF_8)) {
            StringBuilder sb = new StringBuilder(4096);
            char[] buf = new char[4096];
            int charsRead;
            while ((charsRead = r.read(buf)) != -1) {
                sb.append(buf, 0, charsRead);
            }
            return sb.toString();
        }
    }

    public static void writeStringToOutputStream(OutputStream out, String str) throws IOException {
        out.write(str.getBytes(StandardCharsets.UTF_8));
    }
}
