package io.github.medaka0213.hermes;

import android.content.Context;
import java.util.List;
import javax.crypto.KeyGenerator;
import okhttp3.Cookie;
import okhttp3.HttpUrl;
import org.junit.Test;
import org.junit.runner.RunWith;
import org.robolectric.RobolectricTestRunner;
import org.robolectric.annotation.Config;
import static org.junit.Assert.*;

@RunWith(RobolectricTestRunner.class)
@Config(sdk = 34)
public class ChatAccessTest {
    static final String SERVER = "https://home.example.org";
    @Test public void onlySameServerCanRestoreWithSameKeyAndLogoutRevokesBinding() throws Exception {
        Context app = org.robolectric.RuntimeEnvironment.getApplication();
        var key = KeyGenerator.getInstance("AES").generateKey();
        var first = new ChatAccess(app, () -> key);
        var url = HttpUrl.get(SERVER + "/api/webapp/socket-ticket");
        var cookie = Cookie.parse(url, "session=only-for-tests; Secure; HttpOnly; Path=/");
        var jar = new Gateway.Cookies(SERVER);
        jar.saveFromResponse(url, List.of(cookie));
        String tag = first.login(SERVER, jar, "tester");
        assertTrue(first.persist(SERVER));
        assertFalse(app.getSharedPreferences("access", 0).getAll().toString().contains("only-for-tests"));
        var next = new ChatAccess(app, () -> key);
        assertNull(next.open("https://other.example.org"));
        assertEquals(List.of(cookie), next.open(SERVER).loadForRequest(url));
        assertEquals(tag, next.binding());
        next.clear();
        assertNull(next.open(SERVER));
        assertNotEquals(tag, next.binding());
        assertNull(new ChatAccess(app, () -> key).open(SERVER));
    }
}
