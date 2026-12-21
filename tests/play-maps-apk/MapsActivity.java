// SPDX-License-Identifier: GPL-3.0-only
package org.shiraz.mapsfixture;

import android.app.Activity;
import android.content.Context;
import android.os.Bundle;
import android.os.IBinder;
import android.os.RemoteException;
import android.view.View;
import com.google.android.gms.dynamic.IObjectWrapper;
import com.google.android.gms.dynamic.ObjectWrapper;
import com.google.android.gms.dynamite.IDynamiteLoader;
import com.google.android.gms.maps.GoogleMapOptions;
import com.google.android.gms.maps.internal.ICreator;
import com.google.android.gms.maps.internal.IGoogleMapDelegate;
import com.google.android.gms.maps.internal.IMapViewDelegate;
import com.google.android.gms.maps.internal.IOnCameraIdleListener;
import com.google.android.gms.maps.internal.IOnMapClickListener;
import com.google.android.gms.maps.internal.IOnMapLoadedCallback;
import com.google.android.gms.maps.internal.IOnMapReadyCallback;
import com.google.android.gms.maps.model.CameraPosition;
import com.google.android.gms.maps.model.CircleOptions;
import com.google.android.gms.maps.model.LatLng;
import com.google.android.gms.maps.model.MarkerOptions;
import com.google.android.gms.maps.model.PolylineOptions;

/** Stock-SDK activity using independently built microG client proxies. No Shiraz classes or permissions. */
public final class MapsActivity extends Activity {
    private static final String GMS = "com.google.android.gms";
    private IMapViewDelegate view;

    @Override public void onCreate(Bundle state) {
        super.onCreate(state);
        try {
            Context remote = createPackageContext(GMS, CONTEXT_INCLUDE_CODE | CONTEXT_IGNORE_SECURITY);
            Class<?> loaderType = remote.getClassLoader().loadClass(GMS + ".chimera.container.DynamiteLoaderImpl");
            IDynamiteLoader loader = IDynamiteLoader.Stub.asInterface((IBinder) loaderType.newInstance());
            IObjectWrapper context = ObjectWrapper.wrap(this);
            String name = GMS + ".maps_dynamite";
            int version = loader.getModuleVersion(context, name);
            Context module = (Context) ObjectWrapper.unwrap(loader.createModuleContextV2(context, name, version));
            Class<?> type = module.getClassLoader().loadClass(GMS + ".maps.internal.CreatorImpl");
            ICreator creator = ICreator.Stub.asInterface((IBinder) type.newInstance());
            creator.initV2(ObjectWrapper.wrap(getResources()), version);
            GoogleMapOptions options = new GoogleMapOptions().mapType(1).zoomControlsEnabled(true)
                    .compassEnabled(true).minZoomPreference(1).maxZoomPreference(22)
                    .camera(new CameraPosition(new LatLng(46.4, 14.5), 5.25f, 0, 0));
            view = creator.newMapViewDelegate(context, options);
            view.onCreate(state);
            setContentView((View) ObjectWrapper.unwrap(view.getView()));
            view.getMapAsync(new IOnMapReadyCallback.Stub() {
                @Override public void onMapReady(IGoogleMapDelegate map) throws RemoteException { populate(map); }
            });
        } catch (Exception e) { throw new IllegalStateException("Start with --enable-google-services", e); }
    }

    private void populate(final IGoogleMapDelegate map) throws RemoteException {
        LatLng munich = new LatLng(48.137, 11.575);
        LatLng vienna = new LatLng(48.209, 16.373);
        LatLng budapest = new LatLng(47.498, 19.04);
        map.addCircle(new CircleOptions().center(vienna).radius(105000).strokeColor(0x885849b0)
                .strokeWidth(1.5f).fillColor(0x335849b0).visible(true));
        map.addPolyline(new PolylineOptions().add(munich, vienna, budapest).startCap(null).endCap(null)
                .geodesic(true).color(0xff5644be).width(4).visible(true));
        add(map, munich, "Munich");
        add(map, vienna, "Vienna");
        add(map, budapest, "Budapest");
        map.setOnMapLoadedCallback(new IOnMapLoadedCallback.Stub() {
            @Override public void onMapLoaded() { System.out.println("SHIRAZ_MAP_FIXTURE_READY"); }
        });
        map.setCameraIdleListener(new IOnCameraIdleListener.Stub() {
            @Override public void onCameraIdle() throws RemoteException {
                System.out.println("SHIRAZ_MAP_FIXTURE_ZOOM " + map.getCameraPosition().zoom);
            }
        });
        map.setOnMapClickListener(new IOnMapClickListener.Stub() {
            @Override public void onMapClick(LatLng point) { System.out.println("SHIRAZ_MAP_FIXTURE_TAP"); }
        });
    }

    private static void add(IGoogleMapDelegate map, LatLng position, String title) throws RemoteException {
        map.addMarker(new MarkerOptions().position(position).title(title).snippet("Offline map")
                .visible(true).draggable(true).infoWindowAnchor(.5f, 0));
    }

    @Override public void onResume() {
        super.onResume();
        try { if (view != null) view.onResume(); }
        catch (RemoteException e) { throw new IllegalStateException(e); }
    }

    @Override public void onPause() {
        try { if (view != null) view.onPause(); }
        catch (RemoteException e) { throw new IllegalStateException(e); }
        super.onPause();
    }

    @Override public void onSaveInstanceState(Bundle state) {
        super.onSaveInstanceState(state);
        try { if (view != null) view.onSaveInstanceState(state); }
        catch (RemoteException e) { throw new IllegalStateException(e); }
    }

    @Override public void onDestroy() {
        try { if (view != null) view.onDestroy(); }
        catch (RemoteException e) { throw new IllegalStateException(e); }
        super.onDestroy();
    }
}
