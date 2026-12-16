package io.github.medaka0213.hermes;

import android.app.*;
import android.content.*;
import android.graphics.*;
import android.graphics.drawable.GradientDrawable;
import android.os.*;
import android.text.InputFilter;
import android.view.*;
import android.view.inputmethod.*;
import android.widget.*;
import org.json.*;

public final class TrialActivity extends Activity {
    static final int BG=0xffe6e8e4, CARD=0xfff7f8f6, BEZEL=0xff0e0f10, SIGNAL=0xffe04318, GREEN=0xff0b8a55, MUTED=0xff4d514b, INK=0xff0e0f10;
    TrialApp app;
    FrameLayout frame;
    LinearLayout thread;
    ScrollView scroll;
    TextView status, send;
    EditText entry;
    View viewer;
    String painted="";
    int dp(float x){return Math.round(getResources().getDisplayMetrics().density*x);}
    GradientDrawable round(int color,int radius){
        GradientDrawable b=new GradientDrawable(); b.setColor(color);b.setCornerRadius(dp(radius));return b;
    }
    TextView text(String value,int size,int color){
        TextView t=new TextView(this);t.setText(value);t.setTextColor(color);t.setTextSize(size);
        t.setGravity(Gravity.CENTER_VERTICAL);t.setIncludeFontPadding(false);return t;
    }
    LinearLayout row(){LinearLayout r=new LinearLayout(this);r.setGravity(Gravity.CENTER_VERTICAL);return r;}
    LinearLayout.LayoutParams flex(){return new LinearLayout.LayoutParams(0,-2,1);}
    TextView button(String name){
        TextView t=text(name,14,0xfff4f5f3);t.setGravity(Gravity.CENTER);t.setTypeface(Typeface.MONOSPACE,Typeface.BOLD);
        t.setBackgroundResource(R.drawable.primary);t.setPadding(dp(18),0,dp(18),0);t.setMinHeight(dp(48));
        t.setFocusable(true);return t;
    }
    // This screen's own colours are for a light background, so its drawables must not turn dark.
    @Override protected void attachBaseContext(Context base){super.attachBaseContext(ThemeMode.night(base,false));}
    @Override public void onCreate(Bundle saved){
        super.onCreate(saved);
        app=(TrialApp)getApplication();
        app.startTrial();
        frame=new FrameLayout(this);
        LinearLayout surface=new LinearLayout(this);surface.setOrientation(LinearLayout.VERTICAL);
        surface.setBackgroundColor(BG);surface.setPadding(0,0,0,dp(8));
        frame.addView(surface,-1,-1);setContentView(frame);
        LinearLayout header=row();header.setBackgroundColor(BEZEL);header.setPadding(dp(16),0,dp(16),0);
        ImageView mark=new ImageView(this);mark.setImageResource(R.drawable.wing);mark.setColorFilter(SIGNAL);
        header.addView(mark,dp(22),dp(22));
        TextView title=text("  Hermes  /  実機試験",14,0xfff4f5f3);title.setTypeface(Typeface.MONOSPACE,Typeface.BOLD);
        header.addView(title,flex());
        status=text("接続中",12,GREEN);status.setTypeface(Typeface.MONOSPACE,Typeface.BOLD);header.addView(status);
        surface.addView(header,-1,dp(46));
        View line=new View(this);line.setBackgroundColor(0xffbdc1bb);surface.addView(line,-1,dp(1));
        scroll=new ScrollView(this);scroll.setFillViewport(true);
        thread=new LinearLayout(this);thread.setOrientation(LinearLayout.VERTICAL);
        thread.setGravity(Gravity.BOTTOM);thread.setPadding(dp(14),dp(8),dp(14),dp(10));
        scroll.addView(thread,-1,-2);surface.addView(scroll,new LinearLayout.LayoutParams(-1,0,1));
        LinearLayout compose=row();compose.setBackgroundResource(R.drawable.composer_deck);compose.setPadding(dp(12),dp(8),dp(12),dp(8));entry=new EditText(this);
        entry.setMinHeight(dp(48));entry.setMaxLines(3);entry.setSingleLine(false);
        entry.setImeOptions(EditorInfo.IME_FLAG_NO_EXTRACT_UI | EditorInfo.IME_FLAG_NO_FULLSCREEN | EditorInfo.IME_ACTION_NONE);
        entry.setTextSize(15);entry.setTextColor(INK);entry.setHintTextColor(0xff757a73);
        entry.setPadding(dp(12),dp(8),dp(12),dp(8));entry.setBackgroundResource(R.drawable.input);
        entry.setFilters(new InputFilter[]{new InputFilter.LengthFilter(4000)});entry.setSaveEnabled(false);
        entry.setImportantForAutofill(View.IMPORTANT_FOR_AUTOFILL_NO);
        compose.addView(entry,flex());send=button("送信");
        send.setOnClickListener(v->app.send(entry.getText().toString()));
        LinearLayout.LayoutParams lp=new LinearLayout.LayoutParams(-2,dp(48));lp.leftMargin=dp(10);
        compose.addView(send,lp);surface.addView(compose,-1,-2);
        render();
    }
    @Override public void onResume(){super.onResume();app.visible=this;app.notifications.cancel(1);render();}
    @Override public void onPause(){if(app.visible==this)app.visible=null;super.onPause();}
    @Override protected void onNewIntent(Intent intent){super.onNewIntent(intent);closeImage();atEnd();}
    void atEnd(){scroll.post(()->scroll.fullScroll(View.FOCUS_DOWN));}
    void sent(String original){
        if(entry.getText().toString().equals(original))entry.setText("");
        getSystemService(InputMethodManager.class).hideSoftInputFromWindow(entry.getWindowToken(),0);
        entry.clearFocus();atEnd();
    }
    void bubble(String body,boolean user,boolean question){
        TextView t=text(body,15,question?0xff9c290b:user?0xfff4f5f3:INK);t.setLineSpacing(dp(2),1);t.setTextIsSelectable(true);
        t.setBackground(round(question?0xfffdece7:user?BEZEL:CARD,3));
        t.setMaxWidth(Math.max(dp(244),(int)(getResources().getDisplayMetrics().widthPixels*.79)));
        t.setPadding(dp(14),dp(10),dp(14),dp(10));
        LinearLayout.LayoutParams p=new LinearLayout.LayoutParams(-2,-2);p.gravity=user?Gravity.END:Gravity.START;p.topMargin=dp(6);
        thread.addView(t,p);
    }
    void picture(){
        if(app.image==null){
            TextView hint=text(app.failedImage?"画像を再読み込み  ↻":"画像を読み込み中…",14,SIGNAL);
            hint.setOnClickListener(v->app.loadImage());thread.addView(hint,-2,dp(48));
            if(!app.failedImage)app.loadImage();return;
        }
        ImageView img=new ImageView(this);img.setImageBitmap(app.image);img.setAdjustViewBounds(true);
        img.setContentDescription("返信画像を拡大");img.setOnClickListener(v->openImage());
        img.setMaxWidth(dp(330));img.setMaxHeight(dp(130));img.setScaleType(ImageView.ScaleType.FIT_START);
        img.setPadding(0,dp(7),0,0);thread.addView(img,-2,-2);
    }
    void render(){
        JSONObject s=app.state;
        JSONObject q=s==null?null:s.optJSONObject("question");
        boolean busy=s!=null && s.optBoolean("running");
        String label=!app.online?"再接続待ち":app.sending?"送信中":!app.problem.isEmpty()?app.problem:q!=null?"回答待ち":busy?"実行中":"接続済み";
        status.setText("●  "+label);
        send.setEnabled(app.online && !app.sending && (!busy || q!=null));send.setAlpha(send.isEnabled()?1f:.48f);
        send.setText(q==null?"送信":"回答");entry.setHint(q!=null?"質問への回答を入力":"Hermes にメッセージ");
        String fingerprint=String.valueOf(s)+app.online+(app.image!=null)+app.failedImage+app.notifications.areNotificationsEnabled();
        if(painted.equals(fingerprint))return;
        painted=fingerprint;thread.removeAllViews();
        if(!app.notifications.areNotificationsEnabled() && Build.VERSION.SDK_INT>=33){
            TextView allow=button("通知を設定");allow.setOnClickListener(v->requestPermissions(new String[]{android.Manifest.permission.POST_NOTIFICATIONS},2));thread.addView(allow,-2,dp(48));
        }
        JSONArray messages=s==null?null:s.optJSONArray("messages");
        if(messages==null || messages.length()==0){
            TextView title=text(app.online?"実機と接続しました":"検証用 PC に接続中",22,INK);title.setTypeface(Typeface.DEFAULT_BOLD);
            thread.setGravity(Gravity.CENTER);thread.addView(title,-2,dp(42));
            thread.addView(text(app.online?"この会話には PC からも参加できます。":"検証用の接続が必要です。",14,MUTED),-2,dp(36));
        }else{
            thread.setGravity(Gravity.BOTTOM);
            for(int n=0;n<messages.length();n++){
                JSONObject part=messages.optJSONObject(n);if(part==null)continue;
                if(part.optString("role").equals("image")) picture();
                else bubble(part.optString("text"),"user".equals(part.optString("role")),false);
            }
        }
        if(q!=null){
            bubble("回答待ち   ·   "+q.optString("question"),false,true);
            JSONArray choices=q.optJSONArray("choices");
            if(choices!=null && choices.length()>0){
                HorizontalScrollView strip=new HorizontalScrollView(this);LinearLayout list=row();
                for(int n=0;n<choices.length();n++){
                    String option=choices.optString(n);TextView btn=button(option);
                    btn.setOnClickListener(v->entry.setText(option));list.addView(btn);
                }
                strip.addView(list);thread.addView(strip,-1,dp(52));
            }
        }
        atEnd();
    }
    void openImage(){
        if(viewer!=null)return;
        FrameLayout layer=new FrameLayout(this);layer.setBackgroundColor(0xff070d12);
        Zoom photo=new Zoom(this);photo.setImageBitmap(app.image);photo.setContentDescription("返信画像・ダブルタップでも拡大");
        layer.addView(photo,-1,-1);TextView close=button("閉じる");close.setOnClickListener(v->closeImage());
        FrameLayout.LayoutParams p=new FrameLayout.LayoutParams(-2,dp(48),Gravity.TOP|Gravity.END);
        p.setMargins(0,dp(12),dp(12),0);layer.addView(close,p);
        viewer=layer;frame.addView(layer,-1,-1);
    }
    void closeImage(){if(viewer!=null){frame.removeView(viewer);viewer=null;}}
    @Override public void onBackPressed(){if(viewer!=null)closeImage();else super.onBackPressed();}

    static final class Zoom extends ImageView {
        final ScaleGestureDetector scale;
        final GestureDetector pan;
        Zoom(Context context){
            super(context);setScaleType(ScaleType.FIT_CENTER);
            scale=new ScaleGestureDetector(context,new ScaleGestureDetector.SimpleOnScaleGestureListener(){
                @Override public boolean onScale(ScaleGestureDetector d){
                    zoom(getScaleX()*d.getScaleFactor());return true;
                }
            });
            pan=new GestureDetector(context,new GestureDetector.SimpleOnGestureListener(){
                @Override public boolean onDown(MotionEvent e){return true;}
                @Override public boolean onDoubleTap(MotionEvent e){zoom(getScaleX()>1?1:2);return true;}
                @Override public boolean onScroll(MotionEvent a, MotionEvent b,float x,float y){
                    if(!scale.isInProgress()) move(getTranslationX()-x,getTranslationY()-y);return true;
                }
            });
        }
        void zoom(float z){z=Math.max(1f,Math.min(5f,z));setScaleX(z);setScaleY(z);move(getTranslationX(),getTranslationY());}
        void move(float x,float y){float w=getWidth()*(getScaleX()-1)/2,h=getHeight()*(getScaleY()-1)/2;
            setTranslationX(Math.max(-w,Math.min(w,x)));setTranslationY(Math.max(-h,Math.min(h,y)));}
        @Override public boolean onTouchEvent(MotionEvent e){scale.onTouchEvent(e);pan.onTouchEvent(e);return true;}
    }
}