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
        if (root == null) {
            throw new SecurityException("Cache root directory must not be null");
        }
        if (path == null) {
            throw new SecurityException("Cache path must not be null");
        }

        String canonicalRoot;
        try {
            canonicalRoot = root.getCanonicalPath();
        } catch (IOException e) {
            throw new SecurityException("Unable to resolve canonical cache root", e);
        }
        String canonicalRootPrefix = canonicalRoot.endsWith(File.separator)
                ? canonicalRoot
                : canonicalRoot + File.separator;

        File f = root;
        for (int i = 0; i < path.length; i++) {
            String component = path[i];
            if (!isSafePathComponent(component)) {
                throw new SecurityException("Invalid cache path component");
            }

            File next = new File(f, component);
            String canonicalNext;
            try {
                canonicalNext = next.getCanonicalPath();
            } catch (IOException e) {
                throw new SecurityException("Unable to resolve canonical cache path", e);
            }
            if (!canonicalNext.startsWith(canonicalRootPrefix)) {
                throw new SecurityException("Cache path escapes root directory");
            }

            if (i == path.length - 1 && createPath) {
                f.mkdirs();
            }

            f = next;
        }
        return f;
    }

    private static boolean isSafePathComponent(String component) {
        return component != null
                && !component.isEmpty()
                && !".".equals(component)
                && !"..".equals(component)
                && component.indexOf('/') < 0
                && component.indexOf('\\') < 0
                && component.indexOf('\0') < 0;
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
        return new BufferedInputStream(new FileInputStream(openPath(false, root, path)));
    }

    public static OutputStream openCacheFileForOutput(File root, String... path) throws FileNotFoundException {
        return new BufferedOutputStream(new FileOutputStream(openPath(true, root, path)));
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
