package io.github.medaka0213.hermes;

import java.util.List;
import okhttp3.Cookie;
import okhttp3.HttpUrl;
import org.junit.Test;
import static org.junit.Assert.*;

public class GatewayTest {
    @Test public void expandedIpv6MatchesOnlyItsCanonicalHttpsOrigin() {
        String origin = Webapp.address("https://[2001:0db8:0000:0000:0000:0000:0000:0001]:9443");
        Gateway.Cookies cookies = new Gateway.Cookies(origin);
        HttpUrl login = HttpUrl.get(origin + "/auth/password-login");
        Cookie sample = Cookie.parse(login, "session=fixture; Path=/; HttpOnly");
        cookies.saveFromResponse(login, List.of(sample));
        HttpUrl ticket = HttpUrl.get("https://[2001:db8::1]:9443/api/webapp/socket-ticket?socket=gateway");
        assertEquals(List.of(sample), cookies.loadForRequest(ticket));
        for (String other : List.of("http://[2001:db8::1]:9443/", "https://[2001:db8::2]:9443/", "https://[2001:db8::1]/")) {
            HttpUrl url = HttpUrl.get(other);
            assertTrue(cookies.loadForRequest(url).isEmpty());
            cookies.saveFromResponse(url, List.of(Cookie.parse(url, "session=other; Path=/")));
        }
        assertEquals(List.of(sample), cookies.loadForRequest(ticket));
    }

    @Test public void signInIsIsolatedByOriginAndClearedOnExit() {
        Gateway.Cookies cookies = new Gateway.Cookies("https://example.org");
        HttpUrl url = HttpUrl.get("https://example.org/auth/password-login");
        Cookie sample = Cookie.parse(url, "session=fixture; Secure; Path=/; HttpOnly");
        cookies.saveFromResponse(url, List.of(sample));
        assertEquals(List.of(sample), cookies.loadForRequest(HttpUrl.get("https://example.org/api/webapp/socket-ticket?socket=gateway")));
        for (String other : List.of("http://example.org/", "https://sub.example.org/", "https://example.org:9443/")) {
            assertTrue(cookies.loadForRequest(HttpUrl.get(other)).isEmpty());
        }
        cookies.clear();
        cookies.saveFromResponse(url, List.of(sample)); // A cancelled response arrives after exit.
        assertTrue(cookies.loadForRequest(url).isEmpty());
    }
}
