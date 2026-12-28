package com.limelight.utils;

import com.limelight.grid.assets.BoxArtCache;

import org.junit.Rule;
import org.junit.Test;
import org.junit.rules.TemporaryFolder;

import java.io.File;
import java.io.FileNotFoundException;
import java.io.IOException;
import java.nio.file.Files;
import java.util.UUID;

import static org.junit.Assert.*;
import static org.junit.Assume.assumeNoException;

public class CacheHelperTest {
    @Rule public final TemporaryFolder storage = new TemporaryFolder();

    @Test public void validApplicationListsAreIndependent() throws IOException {
        File root = storage.getRoot();
        for (String host : new String[] {"host-1", "host-2"}) {
            try (var out = CacheHelper.openCacheFileForOutput(root, "applist", host)) {
                CacheHelper.writeStringToOutputStream(out, host);
            }
        }
        for (String host : new String[] {"host-1", "host-2"}) {
            try (var in = CacheHelper.openCacheFileForInput(root, "applist", host)) {
                assertEquals(host, CacheHelper.readInputStreamToString(in));
            }
        }
    }

    @Test public void invalidComponentsDoNotCreateDirectoriesOrFailThePoller() {
        File root = storage.getRoot();
        assertThrows(SecurityException.class, () -> CacheHelper.openPath(true, null, "applist"));
        assertThrows(SecurityException.class, () -> CacheHelper.openPath(true, root));
        assertThrows(SecurityException.class, () -> CacheHelper.openPath(true, root, (String[]) null));
        for (String name : new String[] {null, "", ".", "..", "a/b", "a\\b", "a\0b"}) {
            assertThrows(SecurityException.class, () -> CacheHelper.openPath(true, root, "applist", name));
            assertThrows(FileNotFoundException.class, () -> CacheHelper.openCacheFileForOutput(root, "applist", name));
            assertThrows(FileNotFoundException.class, () -> CacheHelper.openCacheFileForInput(root, "applist", name));
        }
        assertFalse(new File(root, "applist").exists());
    }

    @Test public void invalidCacheDirectoryIsTreatedAsUnavailable() throws IOException {
        File root = storage.getRoot();
        File entry = storage.newFile("applist");
        assertThrows(FileNotFoundException.class, () -> CacheHelper.openCacheFileForOutput(root, "applist", "host"));
        assertTrue(entry.isFile());
    }

    @Test public void cacheAliasesCannotCrossHostOrCategoryBoundaries() throws IOException {
        File root = storage.getRoot();
        File posters = storage.newFolder("boxart");
        File other = storage.newFolder("boxart", UUID.randomUUID().toString());
        String host = UUID.randomUUID().toString();
        try {
            Files.createSymbolicLink(new File(posters, host).toPath(), other.toPath());
            Files.createSymbolicLink(new File(root, "applist").toPath(), posters.toPath());
        } catch (UnsupportedOperationException unsupported) {
            assumeNoException("Test requires symbolic links", unsupported);
        } catch (IOException failure) {
            if (File.separatorChar != '\\') throw failure;
            assumeNoException("Windows account cannot create symbolic links", failure);
        }
        assertThrows(IOException.class, () -> BoxArtCache.file(root, host, 100));
        assertThrows(FileNotFoundException.class, () -> CacheHelper.openCacheFileForOutput(root, "applist", host));
    }
}
