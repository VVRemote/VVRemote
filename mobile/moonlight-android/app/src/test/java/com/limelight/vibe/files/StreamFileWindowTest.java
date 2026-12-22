package com.limelight.vibe.files;

import android.app.Activity;
import android.app.Dialog;
import android.os.Looper;
import android.view.MotionEvent;
import android.view.View;
import android.widget.FrameLayout;
import android.widget.ListView;

import com.limelight.R;
import com.limelight.shadows.ShadowMoonBridge;
import com.limelight.vibe.VibeEd25519IdentityManager;
import com.limelight.vibe.VibeHostDiscoveryBridge;

import org.json.JSONArray;
import org.json.JSONObject;
import org.junit.After;
import org.junit.Before;
import org.junit.Test;
import org.junit.runner.RunWith;
import org.robolectric.Robolectric;
import org.robolectric.RobolectricTestRunner;
import org.robolectric.Shadows;
import org.robolectric.annotation.Config;
import org.robolectric.util.ReflectionHelpers;
import java.util.ArrayList;
import java.util.List;
import java.util.concurrent.CopyOnWriteArrayList;
import java.util.concurrent.atomic.AtomicInteger;
import java.util.concurrent.atomic.AtomicReference;
import java.util.function.BooleanSupplier;

import static org.junit.Assert.*;
import static org.mockito.ArgumentMatchers.*;
import static org.mockito.Mockito.*;

@RunWith(RobolectricTestRunner.class)
@Config(sdk=33,qualifiers="w1280dp-h840dp-land-night-mdpi",shadows=ShadowMoonBridge.class)
public class StreamFileWindowTest {
    private static final String HOST = "7e".repeat(32);
    private static final String DIR = "D:\\documents\\notes";
    private Activity a;
    private VibeFileTransferManager previous;
    private View owner;
    private StreamFileWindow.State state;
    private final List<VibeFileBrowserController> controllers = new ArrayList<>();

    @Before public void setup() {
        // Each Robolectric Application owns a distinct cache and download staging directory.
        previous = ReflectionHelpers.getStaticField(VibeFileTransferManager.class, "sInstance");
        ReflectionHelpers.setStaticField(VibeFileTransferManager.class, "sInstance", null);
        a = Robolectric.buildActivity(Activity.class).setup().get();
        a.setTheme(R.style.AppTheme);
        owner = new FrameLayout(a);
        owner.layout(0, 0, 1280, 840);
        state = StreamFileWindow.State.of(owner);
    }

    @After public void cleanup() {
        for (VibeFileBrowserController c : controllers) c.destroy();
        VibeFileSessionPool.setTransportBackendForTest(null);
        ReflectionHelpers.setStaticField(VibeFileTransferManager.class, "sInstance", previous);
        a.finish();
    }

    private Dialog newDialog() {
        Dialog d = new Dialog(a, R.style.VibeProgressDialogTheme);
        d.setContentView(R.layout.vibe_file_transfer_panel);
        return d;
    }

    private static void send(View v,int action,float x,float y) {
        MotionEvent e = MotionEvent.obtain(0,1,action,x,y,0);
        try { assertTrue(v.dispatchTouchEvent(e)); }
        finally { e.recycle(); }
    }

    @Test public void dragDoesNotClickTitleAndReopenRestoresClampedBounds() {
        Dialog d = newDialog();
        StreamFileWindow w = new StreamFileWindow(owner,d,state);
        d.show();
        View title = d.findViewById(R.id.vibeFtHostSwitcher);
        View grip = d.findViewById(R.id.vibeFtDragHandle);
        assertEquals(View.VISIBLE,grip.getVisibility());
        AtomicInteger taps = new AtomicInteger();
        title.setOnClickListener(v -> taps.incrementAndGet());
        send(title,MotionEvent.ACTION_DOWN,50,10);
        send(title,MotionEvent.ACTION_UP,51,10);
        assertEquals(1,taps.get());
        int initial = d.getWindow().getAttributes().x;
        send(title,MotionEvent.ACTION_DOWN,80,30);
        send(title,MotionEvent.ACTION_MOVE,-270,68);
        send(title,MotionEvent.ACTION_UP,-270,68);
        assertEquals(1,taps.get());
        int x = d.getWindow().getAttributes().x, y = d.getWindow().getAttributes().y;
        assertTrue(x<initial);
        w.detach();
        d.dismiss();
        Dialog reopened = newDialog();
        StreamFileWindow again = new StreamFileWindow(owner,reopened, StreamFileWindow.State.of(owner));
        reopened.show();
        assertEquals(x,reopened.getWindow().getAttributes().x);
        assertEquals(y,reopened.getWindow().getAttributes().y);
        View header = reopened.findViewById(R.id.vibeFtHeader);
        send(header,MotionEvent.ACTION_DOWN,1,1);
        send(header,MotionEvent.ACTION_MOVE,-5000,5000);
        send(header,MotionEvent.ACTION_UP,-5000,5000);
        assertEquals(0f,state.horizontal,0.001);
        assertEquals(1f,state.vertical,0.001);
        owner.layout(0,0,360,520);
        var lp = reopened.getWindow().getAttributes();
        assertTrue(lp.x>=0 && lp.y>=0 && lp.x+lp.width<=360 && lp.y+lp.height<=520);
        owner.layout(0,0,1280,840);
        assertTrue(reopened.getWindow().getAttributes().x < initial);
        assertNotSame(state,StreamFileWindow.State.of(new View(a)));
        again.detach();
        reopened.dismiss();
    }

    @Test public void positioningAndDirectoryStaySessionScopedAndHostSpecific() {
        ListView list = new ListView(a);
        state.loaded(HOST,DIR,list);
        assertEquals("",state.path("another"));
        assertEquals("",StreamFileWindow.State.of(new View(a)).path(HOST));
        assertFalse(state.unavailable(HOST,DIR,"connection aborted"));
        assertFalse(state.unavailable(HOST,"D:\\other","ERR:3:gone"));
        assertEquals(DIR,state.path(HOST));
        assertTrue(state.unavailable(HOST,DIR,"ERR:2:denied"));
        assertEquals("",state.path(HOST));
        assertFalse(state.unavailable(HOST,"","ERR:3:gone"));
    }

    private ListView items(int count) {
        ListView list = new ListView(a);
        String[] names = new String[count];
        for (int i = 0; i < count; i++) names[i] = "item" + i;
        list.setAdapter(new android.widget.ArrayAdapter<>(a, android.R.layout.simple_list_item_1, names));
        layoutList(list);
        return list;
    }

    private void layoutList(ListView list) {
        list.measure(View.MeasureSpec.makeMeasureSpec(420,View.MeasureSpec.EXACTLY),
                View.MeasureSpec.makeMeasureSpec(250,View.MeasureSpec.EXACTLY));
        list.layout(0,0,420,250);
    }

    @Test public void restoresVerticalOffsetOnlyInTheSameDirectory() {
        ListView initial = items(100);
        state.loaded(HOST,DIR,initial);
        initial.setSelectionFromTop(34,-7);
        layoutList(initial);
        assertEquals(34,initial.getFirstVisiblePosition());
        state.rememberScroll(HOST,DIR,initial);
        ListView reopened = items(100);
        state.loaded(HOST,DIR,reopened);
        layoutList(reopened);
        assertEquals(34,reopened.getFirstVisiblePosition());
        assertEquals(initial.getChildAt(0).getTop(),reopened.getChildAt(0).getTop());
        state.loaded(HOST,"D:\\other",reopened);
        layoutList(reopened);
        assertEquals(0,reopened.getFirstVisiblePosition());
    }

    private VibeFileBrowserController open() {
        var browser = new VibeFileBrowserController(a,new FrameLayout(a),
                VibeHostDiscoveryBridge.deriveUuidFromEd25519Hex(HOST), false,
                mock(VibeFileBrowserController.HostActions.class),state);
        controllers.add(browser);
        return browser;
    }

    private void close(VibeFileBrowserController c) {
        c.destroy();
        controllers.remove(c);
    }

    private void await(BooleanSupplier ready) throws Exception {
        long until=System.nanoTime()+3_000_000_000L;
        while(!ready.getAsBoolean() && System.nanoTime()<until) {
            Thread.sleep(10);
            Shadows.shadowOf(Looper.getMainLooper()).idle();
        }
        assertTrue(ready.getAsBoolean());
    }

    @Test public void freshListingRestoresThenRenameFallsBackToRootsOnlyOnce() throws Exception {
        new VibeEd25519IdentityManager(a).pinHostPublicKey("192.0.2.21:47999",HOST,0xff);
        var backend = mock(VibeFileSessionPool.TransportBackend.class);
        when(backend.connectStandaloneSession(anyString(),anyLong(),eq(HOST))).thenReturn(13L);
        AtomicReference<String> missing = new AtomicReference<>();
        List<String> requested = new CopyOnWriteArrayList<>();
        when(backend.listDirJson(eq(13L),eq(false),anyString())).thenAnswer(invocation -> {
            String path = invocation.getArgument(2);
            requested.add(path);
            if (path.isEmpty()) return "{\"ok\":true,\"mode\":\"roots\",\"drives\":[{\"path\":\"D:\\\\\"}]}";
            if (missing.get()!=null) return missing.get();
            return new JSONObject().put("ok",true).put("path",path).put("parent","D:\\")
                    .put("mode","dir").put("entries",new JSONArray().put(new JSONObject()
                            .put("name","new.txt").put("is_dir",false))).toString();
        });
        VibeFileSessionPool.setTransportBackendForTest(backend);
        var first = open();
        await(() -> !requested.isEmpty());
        first.loadDirectory(DIR);
        await(() -> DIR.equals(first.getCurrentRemoteDir()));
        close(first);
        requested.clear();
        var second = open();
        await(() -> DIR.equals(second.getCurrentRemoteDir()));
        assertEquals(List.of(DIR), requested);
        close(second);
        missing.set("{\"ok\":false,\"error\":\"ERR:3:directory not found\"}");
        requested.clear();
        var restored = open();
        ListView list=restored.getView().findViewById(R.id.vibeFtFileList);
        await(() -> list.getCount() > 0);
        assertEquals(List.of(DIR, ""),requested);
        assertEquals("",restored.getCurrentRemoteDir());
        assertEquals("",state.path(HOST));
        assertEquals(View.GONE,restored.getView().findViewById(R.id.vibeFtUpBtn).getVisibility());
        close(restored);
        requested.clear();
        var last = open();
        await(() -> !requested.isEmpty());
        assertEquals(List.of(""),requested);
        close(last);
    }
}
