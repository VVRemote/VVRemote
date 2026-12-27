package com.limelight;

import android.content.ContentProvider;
import android.content.ContentResolver;
import android.content.ContentValues;
import android.content.UriMatcher;
import android.database.Cursor;
import android.net.Uri;
import android.os.ParcelFileDescriptor;

import com.limelight.grid.assets.DiskAssetLoader;

import java.io.File;
import java.io.FileNotFoundException;
import java.io.IOException;
import java.util.List;
import java.util.regex.Pattern;

public class PosterContentProvider extends ContentProvider {


    public static final String AUTHORITY = "poster." + BuildConfig.APPLICATION_ID;
    public static final String PNG_MIME_TYPE = "image/png";
    public static final int APP_ID_PATH_INDEX = 2;
    public static final int COMPUTER_UUID_PATH_INDEX = 1;
    private static final int BOXART_SEGMENT_INDEX = 0;
    private static final Pattern VALID_UUID_SEGMENT = Pattern.compile("^[A-Za-z0-9_-]{1,128}$");
    private DiskAssetLoader mDiskAssetLoader;

    private static final UriMatcher sUriMatcher;
    private static final String BOXART_PATH = "boxart";
    private static final int BOXART_URI_ID = 1;

    static {
        sUriMatcher = new UriMatcher(UriMatcher.NO_MATCH);
        sUriMatcher.addURI(AUTHORITY, BOXART_PATH + "/*/*", BOXART_URI_ID);
    }

    @Override
    public ParcelFileDescriptor openFile(Uri uri, String mode) throws FileNotFoundException {
        if (uri == null || sUriMatcher.match(uri) != BOXART_URI_ID) {
            throw new FileNotFoundException("Invalid poster URI");
        }
        return openBoxArtFile(uri, mode);
    }

    public ParcelFileDescriptor openBoxArtFile(Uri uri, String mode) throws FileNotFoundException {
        if (!"r".equals(mode)) {
            throw new UnsupportedOperationException("This provider is only for read mode");
        }
        if (uri == null) {
            throw new FileNotFoundException("Invalid poster URI");
        }

        List<String> segments = uri.getPathSegments();
        if (segments == null || segments.size() != 3 || !BOXART_PATH.equals(segments.get(BOXART_SEGMENT_INDEX))) {
            throw new FileNotFoundException("Invalid poster URI path");
        }

        String uuid = segments.get(COMPUTER_UUID_PATH_INDEX);
        if (!isValidUuidSegment(uuid)) {
            throw new FileNotFoundException("Invalid computer UUID");
        }

        int appId;
        try {
            appId = Integer.parseInt(segments.get(APP_ID_PATH_INDEX));
        } catch (NumberFormatException e) {
            throw new FileNotFoundException("Invalid app ID");
        }

        File file = mDiskAssetLoader.getFile(uuid, appId);
        File canonicalFile;
        try {
            File boxArtRoot = mDiskAssetLoader.getBoxArtRoot().getCanonicalFile();
            String boxArtRootPrefix = boxArtRoot.getPath().endsWith(File.separator)
                    ? boxArtRoot.getPath()
                    : boxArtRoot.getPath() + File.separator;
            canonicalFile = file.getCanonicalFile();
            if (!canonicalFile.getPath().startsWith(boxArtRootPrefix)) {
                throw new SecurityException("Boxart path escapes cache directory");
            }
        } catch (IOException e) {
            throw new FileNotFoundException("Unable to resolve boxart file");
        }

        if (canonicalFile.isFile()) {
            return ParcelFileDescriptor.open(canonicalFile, ParcelFileDescriptor.MODE_READ_ONLY);
        }
        throw new FileNotFoundException();
    }

    private static boolean isValidUuidSegment(String uuid) {
        return uuid != null
                && !uuid.isEmpty()
                && VALID_UUID_SEGMENT.matcher(uuid).matches();
    }

    @Override
    public int delete(Uri uri, String selection, String[] selectionArgs) {
        throw new UnsupportedOperationException("This provider is only for read mode");
    }

    @Override
    public String getType(Uri uri) {
        return PNG_MIME_TYPE;
    }

    @Override
    public Uri insert(Uri uri, ContentValues values) {
        throw new UnsupportedOperationException("This provider is only for read mode");
    }

    @Override
    public boolean onCreate() {
        mDiskAssetLoader = new DiskAssetLoader(getContext());
        return true;
    }

    @Override
    public Cursor query(Uri uri, String[] projection, String selection,
                        String[] selectionArgs, String sortOrder) {
        throw new UnsupportedOperationException("This provider doesn't support query");
    }

    @Override
    public int update(Uri uri, ContentValues values, String selection,
                      String[] selectionArgs) {
        throw new UnsupportedOperationException("This provider is support read only");
    }


    public static Uri createBoxArtUri(String uuid, String appId) {
        return new Uri.Builder()
                .scheme(ContentResolver.SCHEME_CONTENT)
                .authority(AUTHORITY)
                .appendPath(BOXART_PATH)
                .appendPath(uuid)
                .appendPath(appId)
                .build();
    }

}
