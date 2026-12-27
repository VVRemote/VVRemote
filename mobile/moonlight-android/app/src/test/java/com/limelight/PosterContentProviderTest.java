package com.limelight;

import android.content.Context;
import android.content.pm.ProviderInfo;
import android.net.Uri;
import android.os.ParcelFileDescriptor;

import com.limelight.grid.assets.BoxArtCache;
import com.limelight.grid.assets.CachedAppAssetLoader;
import com.limelight.grid.assets.DiskAssetLoader;
import com.limelight.nvstream.http.ComputerDetails;
import com.limelight.nvstream.http.NvApp;
import com.limelight.shadows.ShadowMoonBridge;

import org.junit.Before;
import org.junit.Test;
import org.junit.runner.RunWith;
import org.robolectric.RobolectricTestRunner;
import org.robolectric.RuntimeEnvironment;
import org.robolectric.annotation.Config;

import java.io.ByteArrayInputStream;
import java.io.File;
import java.io.FileNotFoundException;
import java.io.IOException;
import java.util.UUID;

import static org.junit.Assert.*;

@RunWith(RobolectricTestRunner.class)
@Config(sdk = 33, shadows = ShadowMoonBridge.class)
public class PosterContentProviderTest {
    private final String host = UUID.randomUUID().toString();
    private final Uri poster = PosterContentProvider.createBoxArtUri(host, "100");
    private final PosterContentProvider provider = new PosterContentProvider();
    private Context context;
    private ProviderInfo info;

    @Before public void setup() {
        context = RuntimeEnvironment.getApplication();
        info = context.getPackageManager().resolveContentProvider(PosterContentProvider.AUTHORITY, 0);
        assertNotNull(info);
        provider.attachInfo(context, info);
    }

    @Test public void manifestIsPrivateAndValidPosterCanBeReadAndRemoved() throws Exception {
        assertFalse(info.exported);
        ComputerDetails pc = new ComputerDetails();
        pc.uuid = host;
        NvApp game = new NvApp();
        game.setAppId(100);
        CachedAppAssetLoader.LoaderTuple entry = new CachedAppAssetLoader.LoaderTuple(pc, game);
        DiskAssetLoader disk = new DiskAssetLoader(context);
        disk.populateCacheWithStream(entry, new ByteArrayInputStream(new byte[] {1, 2, 3}));
        assertTrue(disk.checkCacheExists(entry));
        assertEquals("image/png", provider.getType(poster));
        File actual = BoxArtCache.file(context.getCacheDir(), host, 100);
        assertTrue(actual.isFile());
        assertEquals(new File(context.getCacheDir().getCanonicalFile(), "boxart/" + host + "/100.png"), actual);
        try (ParcelFileDescriptor fd = provider.openFile(poster, "r")) {
            assertEquals(3, fd.getStatSize());
        }
        for (String mode : new String[] { "w", "rw", "wa", null }) {
            assertThrows(FileNotFoundException.class, () -> provider.openFile(poster, mode));
        }
        disk.deleteAssetsForComputer(host);
        assertFalse(disk.checkCacheExists(entry));
        assertThrows(FileNotFoundException.class, () -> provider.openFile(poster, "r"));
    }

    @Test public void posterMustBeARegularFile() throws Exception {
        File directory = BoxArtCache.file(context.getCacheDir(), host, 100);
        assertTrue(directory.mkdirs());
        assertThrows(FileNotFoundException.class, () -> provider.openFile(poster, "r"));
    }

    @Test public void onlyCanonicalHostAndAppIdentifiersAreAccepted() {
        for (String invalid : new String[] {null, "", " ", "abc", host + "_", "a/b", "x%20y", "a.b"}) {
            assertNull(PosterContentProvider.createBoxArtUri(invalid, "100"));
            assertThrows(IOException.class, () -> BoxArtCache.file(context.getCacheDir(), invalid, 100));
        }
        for (String invalid : new String[] {"", null, " 100", "0100", "+100", "100.png", "2147483648", "-0"}) {
            assertNull(PosterContentProvider.createBoxArtUri(host, invalid));
        }
        for (int id : new int[] { Integer.MIN_VALUE, -1, 0, 1, Integer.MAX_VALUE }) {
            assertEquals("image/png", provider.getType(PosterContentProvider.createBoxArtUri(host, Integer.toString(id))));
        }
    }

    @Test public void invalidRoutesHaveNoMimeTypeAndCannotOpen() {
        for (Uri other : new Uri[] {
                poster.buildUpon().authority("unrelated").build(),
                poster.buildUpon().scheme("https").build(),
                poster.buildUpon().path("/posters/" + host + "/100").build(),
                poster.buildUpon().appendPath("more").build(),
                poster.buildUpon().fragment("unknown").build(),
                poster.buildUpon().query("preview").build(),
                poster.buildUpon().encodedPath("/boxart/" + host + "/%31%30%30").build(),
                PosterContentProvider.hostPosters(host) }) {
            assertNull(provider.getType(other));
            assertThrows(FileNotFoundException.class, () -> provider.openFile(other, "r"));
        }
    }
}
