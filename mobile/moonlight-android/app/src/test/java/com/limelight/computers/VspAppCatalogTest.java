package com.limelight.computers;

import com.limelight.nvstream.http.NvHTTP;
import org.junit.Test;
import org.junit.runner.RunWith;
import org.robolectric.RobolectricTestRunner;
import org.robolectric.annotation.Config;
import java.io.StringReader;
import static org.junit.Assert.*;

@RunWith(RobolectricTestRunner.class)
@Config(sdk = 33)
public class VspAppCatalogTest {
    @Test public void publishedNamesIdsAndRemovalSurviveTheRealAppParser() throws Exception {
        VspAppCatalog catalog = VspAppCatalog.parse("{\"apps\":["
                + "{\"id\":3,\"title\":\"编辑器 <A & B>\",\"uuid\":\"u3\",\"hdr\":true},"
                + "{\"id\":3,\"title\":\"duplicate\"}],\"running\":3}");
        assertEquals(3, catalog.running);
        var apps = NvHTTP.getAppListByReader(new StringReader(catalog.xml));
        assertEquals(1, apps.size());
        assertEquals("编辑器 <A & B>", apps.getFirst().getAppName());
        assertEquals(3, apps.getFirst().getAppId());
        assertEquals("u3", apps.getFirst().getAppUUID());
        assertTrue(NvHTTP.getAppListByReader(new StringReader(
                VspAppCatalog.parse("{\"apps\":[]}").xml)).isEmpty());
    }
}
