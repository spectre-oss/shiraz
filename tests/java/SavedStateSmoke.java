// SPDX-License-Identifier: GPL-3.0-only
import android.content.Context;
import android.content.ContextWrapper;
import android.content.res.Resources;
import android.os.Bundle;
import android.os.Looper;
import android.os.Parcel;
import android.os.Parcelable;
import android.preference.*;
import android.util.SparseArray;
import android.view.View;
import android.widget.*;
import java.util.Arrays;
import java.util.HashSet;

public final class SavedStateSmoke {
    private static void check(boolean value, String name) {
        if (!value) throw new AssertionError(name);
    }

    private static Bundle roundTrip(Bundle state) {
        Parcel p = Parcel.obtain();
        try {
            p.writeBundle(state);
            p.setDataPosition(0);
            Bundle value = p.readBundle(SavedStateSmoke.class.getClassLoader());
            check(p.dataAvail() == 0, "trailing hierarchy data");
            return value;
        } finally { p.recycle(); }
    }

    private static void widgets(Context c) {
        EditText text = new EditText(c);
        text.setText("Hafez حافظ");
        text.setSelection(2, 5);
        CheckedTextView checked = new CheckedTextView(c);
        checked.setFreezesText(true);
        checked.setText("nested");
        checked.setChecked(true);
        CheckBox button = new CheckBox(c);
        button.setChecked(true);
        ProgressBar progress = new ProgressBar(c, null, 0);
        progress.setIndeterminate(false);
        progress.setProgress(36);
        progress.setSecondaryProgress(92);
        TimePicker clock = new TimePicker(c);
        clock.setIs24HourView(true);
        clock.setHour(21);
        clock.setMinute(39);
        ListView list = new ListView(c, null, 0);
        list.setChoiceMode(AbsListView.CHOICE_MODE_MULTIPLE);
        list.setAdapter(new ArrayAdapter<String>(c, 0, new String[]{"red", "green", "blue"}) {
            @Override public View getView(int position, View recycled, android.view.ViewGroup parent) {
                View row = recycled == null ? new View(getContext()) : recycled;
                row.setLayoutParams(new AbsListView.LayoutParams(-1, 24));
                return row;
            }
        });
        list.setItemChecked(2, true);
        View[] views = {text, checked, button, progress, clock, list, new Spinner(c),
                new AdapterViewFlipper(c), new ScrollView(c), new HorizontalScrollView(c)};
        SparseArray<Parcelable> states = new SparseArray<Parcelable>();
        for (int i = 0; i < views.length; i++) {
            views[i].setId(500 + i);
            views[i].saveHierarchyState(states);
        }
        Bundle tree = new Bundle();
        tree.putSparseParcelableArray("views", states);
        SparseArray<Parcelable> copy = roundTrip(tree).getSparseParcelableArray("views");
        text.setText("");
        checked.setText("");
        button.setChecked(false);
        checked.setChecked(false);
        progress.setProgress(0);
        progress.setSecondaryProgress(0);
        clock.setHour(0);
        clock.setMinute(0);
        clock.setIs24HourView(false);
        list.clearChoices();
        for (View view : views) {
            check(copy.get(view.getId()).getClass() == states.get(view.getId()).getClass(),
                    "wrong state type for " + view.getClass().getName());
            view.restoreHierarchyState(copy);
        }
        check("Hafez حافظ".contentEquals(text.getText()) && text.getSelectionStart() == 2
                && text.getSelectionEnd() == 5, "editor text and selection");
        check(button.isChecked() && checked.isChecked() && "nested".contentEquals(checked.getText()),
                "checkbox and inherited text state");
        check(progress.getProgress() == 36 && progress.getSecondaryProgress() == 92, "progress");
        check(clock.is24HourView() && clock.getHour() == 21 && clock.getMinute() == 39, "time");
        list.measure(View.MeasureSpec.makeMeasureSpec(240, View.MeasureSpec.EXACTLY),
                View.MeasureSpec.makeMeasureSpec(140, View.MeasureSpec.EXACTLY));
        list.layout(0, 0, 240, 140);
        check(list.isItemChecked(2) && !list.isItemChecked(0), "list choices");
    }

    private static void preferences(Context c) {
        CheckBoxPreference enabled = new CheckBoxPreference(c);
        ListPreference mode = new ListPreference(c);
        MultiSelectListPreference tags = new MultiSelectListPreference(c);
        EditTextPreference name = new EditTextPreference(c);
        Preference[] preferences = {enabled, mode, tags, name};
        for (int i = 0; i < preferences.length; i++) {
            preferences[i].setKey("setting-" + i);
            preferences[i].setPersistent(false);
        }
        enabled.setChecked(true);
        mode.setValue("local");
        HashSet<String> selected = new HashSet<String>(Arrays.asList("a", "c"));
        tags.setValues(selected);
        name.setText("Saved");
        Bundle saved = new Bundle();
        for (Preference pref : preferences) pref.saveHierarchyState(saved);
        Bundle copy = roundTrip(saved);
        enabled.setChecked(false);
        mode.setValue(null);
        tags.setValues(new HashSet<String>());
        name.setText("");
        for (Preference pref : preferences) pref.restoreHierarchyState(copy);
        check(enabled.isChecked() && "local".equals(mode.getValue())
                && selected.equals(tags.getValues()) && "Saved".equals(name.getText()), "preferences");
    }

    public static void main(String[] args) {
        Looper.prepareMainLooper();
        final Resources resources = Resources.shirazOpen(args[0], 96, 160);
        Context context = new ContextWrapper(null) {
            public Resources getResources() { return resources; }
            public Resources.Theme getTheme() { return resources.newTheme(); }
        };
        try {
            org.shiraz.fixture.SavedStateFixture.check(context);
            widgets(context);
            preferences(context);
        } finally { resources.shirazClose(); }
        System.out.println("SAVED_STATE_OK");
    }

    private SavedStateSmoke() {}
}
