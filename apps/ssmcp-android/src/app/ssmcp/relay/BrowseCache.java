package app.ssmcp.relay;

import java.util.LinkedHashMap;

/** Bounded, access-ordered cache. Reads never extend freshness or lifetime. */
final class BrowseCache<T> {
    private static final class Entry<T> {
        final T value;
        final int weight;
        final long since, fresh, maxAge;
        Entry(T value, int weight, long since, long fresh, long maxAge) {
            this.value=value; this.weight=weight; this.since=since; this.fresh=fresh; this.maxAge=maxAge;
        }
    }
    private final LinkedHashMap<String,Entry<T>> entries=new LinkedHashMap<>(16,.75f,true);
    private final int capacity, limit;
    private long weight;
    BrowseCache(int capacity,int limit){ this.capacity=capacity; this.limit=limit; }
    synchronized T get(String key,long now){
        Entry<T> entry=entries.get(key);
        if(entry==null)return null;
        long age=now-entry.since;
        if(age<0 || age>=entry.maxAge){remove(key);return null;}
        return entry.value;
    }
    synchronized boolean fresh(String key,long now){
        if(get(key,now)==null)return false;
        Entry<T> entry=entries.get(key);
        return now-entry.since<entry.fresh;
    }
    synchronized void put(String key,T data,int size,long now,long freshMs,long maxAgeMs){
        remove(key);
        if(size<0 || size>limit || capacity<1 || maxAgeMs<=0 || data==null)return;
        while(entries.size()>=capacity || weight+size>limit)remove(entries.keySet().iterator().next());
        entries.put(key,new Entry<>(data,size,now,freshMs,maxAgeMs));
        weight+=size;
    }
    synchronized void remove(String key){
        Entry<T> item=entries.remove(key);
        if(item!=null)weight-=item.weight;
    }
    synchronized void clear(){entries.clear();weight=0;}
}
