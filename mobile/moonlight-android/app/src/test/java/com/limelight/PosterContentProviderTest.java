package com.limelight;

import android.content.Context;
import android.content.pm.ProviderInfo;
import android.net.Uri;
import android.os.ParcelFileDescriptor;

import com.limelight.grid.assets.DiskAssetLoader;
import com.limelight.shadows.ShadowMoonBridge;
import com.limelight.utils.CacheHelper;

import org.junit.Before;
import org.junit.Test;
import org.junit.runner.RunWith;
import org.robolectric.Robolectric;
import org.robolectric.RobolectricTestRunner;
import org.robolectric.RuntimeEnvironment;
import org.robolectric.annotation.Config;

import java.io.File;
import java.io.FileInputStream;
import java.io.FileNotFoundException;
import java.io.FileOutputStream;
import java.io.IOException;
import java.nio.charset.StandardCharsets;
import java.nio.file.Files;

import static org.junit.Assert.assertEquals;
import static org.junit.Assert.assertNotNull;
import static org.junit.Assert.assertTrue;
import static org.junit.Assert.fail;

@RunWith(RobolectricTestRunner.class)
@Config(sdk = 33, shadows = ShadowMoonBridge.class)
public class PosterContentProviderTest {
    private static final String VALID_UUID_LOWER = "7f4e9c12-a8b0-3561-d4e7-2890ab12cd34";
    private static final String VALID_UUID_UPPER = "01234567-89AB-CDEF-0123-456789ABCDEF";
    private static final int APP_ID = 12345;
    private static final String VALID_CONTENT = "valid-boxart-png";
    private static final String CANARY_CONTENT = "secret-canary-outside-boxart";

    private Context context;
    private PosterContentProvider provider;
    private File cacheDir;
    private File boxartDir;
    private File filesDir;
    private File vspTransfersDir;

    @Before
    public void setUp() throws IOException {
        context = RuntimeEnvironment.getApplication();
        cacheDir = context.getCacheDir();
        boxartDir = new File(cacheDir, "boxart");
        filesDir = context.getFilesDir();
        vspTransfersDir = new File(cacheDir, "vsp_transfers");

        writeTextFile(new File(new File(boxartDir, VALID_UUID_LOWER), APP_ID + ".png"), VALID_CONTENT);
        writeTextFile(new File(new File(boxartDir, VALID_UUID_UPPER), APP_ID + ".png"), VALID_CONTENT);

        // Canary files placed outside cacheDir/boxart/ matching traversal targets
        writeTextFile(new File(filesDir, APP_ID + ".png"), CANARY_CONTENT);
        writeTextFile(new File(vspTransfersDir, APP_ID + ".png"), CANARY_CONTENT);
        writeTextFile(new File(cacheDir, APP_ID + ".png"), CANARY_CONTENT);

        ProviderInfo providerInfo = new ProviderInfo();
        providerInfo.authority = PosterContentProvider.AUTHORITY;
        provider = Robolectric.buildContentProvider(PosterContentProvider.class)
                .create(providerInfo)
                .get();
    }

    @Test
    public void validBoxArtUrisOpenSuccessfully() throws IOException {
        for (String uuid : new String[] {VALID_UUID_LOWER, VALID_UUID_UPPER}) {
            Uri uri = PosterContentProvider.createBoxArtUri(uuid, String.valueOf(APP_ID));
            try (ParcelFileDescriptor pfd = provider.openFile(uri, "r")) {
                assertNotNull("Expected valid ParcelFileDescriptor for " + uuid, pfd);
                assertEquals(VALID_CONTENT, readAll(pfd));
            }
        }
    }

    @Test
    public void traversalAndUnmatchedUrisAreRejected() {
        String authority = PosterContentProvider.AUTHORITY;
        String[][] cases = new String[][] {
                {"encoded_multi_level_files", "content://" + authority + "/boxart/..%2F..%2Ffiles/" + APP_ID},
                {"encoded_sibling_vsp_transfers", "content://" + authority + "/boxart/..%2Fvsp_transfers/" + APP_ID},
                {"plain_dotdot_cache_root", "content://" + authority + "/boxart/../" + APP_ID},
                {"unmatched_prefix_bypass", "content://" + authority + "/notboxart/..%2F..%2Ffiles/" + APP_ID},
                {"single_dot_segment", "content://" + authority + "/boxart/./" + APP_ID},
                {"encoded_backslash", "content://" + authority + "/boxart/..%5Cvsp_transfers/" + APP_ID},
                {"double_encoded_traversal", "content://" + authority + "/boxart/%252e%252e%252fvsp_transfers/" + APP_ID},
                {"extra_path_segment", "content://" + authority + "/boxart/" + VALID_UUID_LOWER + "/extra/" + APP_ID},
                {"wrong_authority", "content://poster.com.example.other/boxart/" + VALID_UUID_LOWER + "/" + APP_ID},
                {"non_numeric_app_id", "content://" + authority + "/boxart/" + VALID_UUID_LOWER + "/not-an-int"}
        };

        for (String[] testCase : cases) {
            String name = testCase[0];
            Uri uri = Uri.parse(testCase[1]);
            assertRejected(name, uri);
        }
    }

    @Test
    public void symlinkEscapingBoxArtDirIsRejected() throws IOException {
        File symlinkDir = new File(boxartDir, "symlink-escape-uuid");
        if (symlinkDir.exists() || Files.isSymbolicLink(symlinkDir.toPath())) {
            Files.delete(symlinkDir.toPath());
        }
        Files.createSymbolicLink(symlinkDir.toPath(), vspTransfersDir.toPath());

        Uri uri = PosterContentProvider.createBoxArtUri("symlink-escape-uuid", String.valueOf(APP_ID));
        assertRejected("symlink_escape_to_vsp_transfers", uri);
    }

    @Test
    public void directoryTargetAndWriteModeAreRejected() {
        File dirTarget = new File(new File(boxartDir, VALID_UUID_LOWER), "99999.png");
        assertTrue(dirTarget.exists() || dirTarget.mkdirs());

        Uri dirUri = PosterContentProvider.createBoxArtUri(VALID_UUID_LOWER, "99999");
        assertRejected("directory_instead_of_file", dirUri);

        Uri validUri = PosterContentProvider.createBoxArtUri(VALID_UUID_LOWER, String.valueOf(APP_ID));
        try {
            provider.openFile(validUri, "w");
            fail("Expected UnsupportedOperationException for write mode");
        } catch (UnsupportedOperationException expected) {
            // Expected
        } catch (FileNotFoundException e) {
            fail("Expected UnsupportedOperationException for write mode, got " + e);
        }
    }

    @Test
    public void cacheHelperAndDiskAssetLoaderRejectTraversal() throws IOException {
        DiskAssetLoader loader = new DiskAssetLoader(context);
        File valid = loader.getFile(VALID_UUID_LOWER, APP_ID);
        assertTrue(valid.getCanonicalPath().startsWith(boxartDir.getCanonicalPath() + File.separator));

        String[] badComponents = new String[] {"..", ".", "../vsp_transfers", "../../files", "a/b", "a\\b", "", null};
        for (String bad : badComponents) {
            try {
                CacheHelper.openPath(false, cacheDir, "boxart", bad, APP_ID + ".png");
                fail("CacheHelper.openPath should reject component: " + bad);
            } catch (SecurityException expected) {
                // Expected
            }
            try {
                loader.getFile(bad, APP_ID);
                fail("DiskAssetLoader.getFile should reject uuid: " + bad);
            } catch (SecurityException expected) {
                // Expected
            }
        }
    }

    private void assertRejected(String caseName, Uri uri) {
        try (ParcelFileDescriptor pfd = provider.openFile(uri, "r")) {
            fail("Case " + caseName + " unexpectedly opened a file descriptor for URI: " + uri);
        } catch (FileNotFoundException | SecurityException expected) {
            // Expected
        } catch (IOException e) {
            fail("Unexpected IOException closing descriptor for " + caseName + ": " + e);
        }
    }

    private static void writeTextFile(File file, String text) throws IOException {
        File parent = file.getParentFile();
        if (parent != null && !parent.exists()) {
            assertTrue(parent.mkdirs());
        }
        try (FileOutputStream out = new FileOutputStream(file)) {
            out.write(text.getBytes(StandardCharsets.UTF_8));
        }
    }

    private static String readAll(ParcelFileDescriptor pfd) throws IOException {
        try (FileInputStream in = new FileInputStream(pfd.getFileDescriptor())) {
            byte[] buf = new byte[1024];
            int len = in.read(buf);
            return len <= 0 ? "" : new String(buf, 0, len, StandardCharsets.UTF_8);
        }
    }
}
