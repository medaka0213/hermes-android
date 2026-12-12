package io.github.medaka0213.hermes;
import static org.junit.Assert.*;
import org.junit.Test;

public class DeliveryTest {
    @Test public void backgroundOnlyOncePerEvent() throws Exception {
        Class<?> rule = Class.forName("io.github.medaka0213.hermes.Delivery");
        Object d=rule.getDeclaredConstructor().newInstance();
        var next=rule.getDeclaredMethod("notifyOnce",String.class,boolean.class);
        assertEquals(false, next.invoke(d,"",false));
        assertEquals(true, next.invoke(d,"a",false));
        assertEquals(false,next.invoke(d,"a",false));
        assertEquals(false,next.invoke(d,"b",true));
        assertEquals(false,next.invoke(d,"b",false));
        assertEquals(false,next.invoke(d,"a",false));
        assertEquals(true,next.invoke(d,"c",false));
    }
}