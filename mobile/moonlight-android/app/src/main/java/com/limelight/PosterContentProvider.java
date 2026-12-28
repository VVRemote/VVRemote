package com.limelight;

import android.content.ContentProvider;
import android.content.ContentResolver;
import android.content.ContentValues;
import android.database.Cursor;
import android.net.Uri;
import android.os.ParcelFileDescriptor;

import com.limelight.grid.assets.BoxArtCache;

import java.io.File;
import java.io.FileNotFoundException;
import java.io.IOException;
import java.util.List;

/** Private provider for individual read grants to Android TV Home. */
public final class PosterContentProvider extends ContentProvider {
    public static final String AUTHORITY = "poster." + BuildConfig.APPLICATION_ID;
    private static final String BOXART_PATH = "boxart";

    public static Uri hostPosters(String uuid) {
        if (!BoxArtCache.validHost(uuid)) return null;
        return new Uri.Builder().scheme(ContentResolver.SCHEME_CONTENT).authority(AUTHORITY)
                .appendPath(BOXART_PATH).appendPath(uuid).build();
    }

    public static Uri createBoxArtUri(String uuid, String appId) {
        Uri host = hostPosters(uuid);
        if (host == null || !BoxArtCache.validId(appId)) return null;
        return host.buildUpon().appendPath(appId).build();
    }

    private static boolean valid(Uri uri) {
        if (uri == null || !uri.isHierarchical() || !ContentResolver.SCHEME_CONTENT.equals(uri.getScheme())
                || !AUTHORITY.equals(uri.getEncodedAuthority()) || uri.getEncodedQuery() != null
                || uri.getEncodedFragment() != null || uri.getEncodedPath() == null
                || uri.getEncodedPath().length() > 56) return false;
        List<String> parts = uri.getPathSegments();
        // Require exactly the representation granted, including separators.
        return parts.size() == 3 && BOXART_PATH.equals(parts.get(0))
                && uri.equals(createBoxArtUri(parts.get(1), parts.get(2)));
    }

    @Override
    public ParcelFileDescriptor openFile(Uri uri, String mode) throws FileNotFoundException {
        if (!"r".equals(mode) || !valid(uri) || getContext() == null) {
            throw new FileNotFoundException("Invalid poster request");
        }
        List<String> parts = uri.getPathSegments();
        try {
            File file = BoxArtCache.file(getContext().getCacheDir(), parts.get(1), Integer.parseInt(parts.get(2)));
            if (file.isFile()) return ParcelFileDescriptor.open(file, ParcelFileDescriptor.MODE_READ_ONLY);
        } catch (IOException | SecurityException unavailable) {
            // Keep internal paths out of errors returned to the launcher.
        }
        throw new FileNotFoundException("Poster unavailable");
    }

    @Override public String getType(Uri uri) {
        return valid(uri) ? "image/png" : null;
    }

    @Override public boolean onCreate() {
        return true;
    }

    @Override public int delete(Uri uri, String selection, String[] args) {
        throw new UnsupportedOperationException("Read only");
    }

    @Override public Uri insert(Uri uri, ContentValues values) {
        throw new UnsupportedOperationException("Read only");
    }

    @Override public Cursor query(Uri uri, String[] projection, String selection, String[] args, String order) {
        throw new UnsupportedOperationException("No query support");
    }

    @Override public int update(Uri uri, ContentValues values, String selection, String[] args) {
        throw new UnsupportedOperationException("Read only");
    }
}
