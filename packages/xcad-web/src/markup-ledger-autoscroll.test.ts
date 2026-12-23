import { mount } from '@vue/test-utils';
import { XCadClient, createLocalAnnotation, type AnnotationItem } from '@xcad/sdk';
import { describe, expect, it, vi } from 'vitest';
import { nextTick } from 'vue';
import MarkupListPanel from './components/MarkupListPanel.vue';
import { SnapshotBlobLruCache } from './snapshot-blob-cache';

function makeAnnotations(count: number): AnnotationItem[] {
  return Array.from({ length: count }, (_, idx) => {
    const n = idx + 1;
    return createLocalAnnotation({
      annotationId: `ann-${n}`,
      docId: 'doc-1',
      layoutName: 'Model',
      kind: 'rev-cloud-leader',
      params: [0, 0, 100, 100],
      contentText: `审图批注 #${n}`,
      authorSub: 'user-1',
      authorName: '审图员',
    });
  });
}

describe('MarkupListPanel.vue — 1C selectedId auto-scroll sync', () => {
  it('calls scrollIntoView({ block: "nearest" }) on the matching row when selectedId changes while panel is open', async () => {
    const client = new XCadClient({
      baseUrl: 'http://127.0.0.1:8090',
      fetchImpl: async () => new Response(null, { status: 404 }),
    });
    const snapshotCache = new SnapshotBlobLruCache(8);
    const items = makeAnnotations(24);

    try {
      const wrapper = mount(MarkupListPanel, {
        props: {
          open: true,
          items,
          selectedId: null,
          reviewerRole: 'reviewer',
          reviewerSub: 'user-1',
          client,
          snapshotCache,
          activeDocId: 'doc-1',
          activeRevNo: 1,
        },
        attachTo: document.body,
      });

      const targetRow = wrapper.get('[data-testid="markup-list-row-ann-20"]').element as HTMLElement;
      const scrollSpy = vi.fn();
      targetRow.scrollIntoView = scrollSpy;

      await wrapper.setProps({ selectedId: 'ann-20' });
      await nextTick();
      await nextTick();

      expect(scrollSpy).toHaveBeenCalledTimes(1);
      expect(scrollSpy).toHaveBeenCalledWith({ block: 'nearest' });

      wrapper.unmount();
    } finally {
      snapshotCache.dispose();
      client.dispose();
    }
  });

  it('calls scrollIntoView({ block: "nearest" }) on the selected row when open flips false -> true with selectedId pre-set', async () => {
    const client = new XCadClient({
      baseUrl: 'http://127.0.0.1:8090',
      fetchImpl: async () => new Response(null, { status: 404 }),
    });
    const snapshotCache = new SnapshotBlobLruCache(8);
    const items = makeAnnotations(24);
    const prevScrollIntoView = HTMLElement.prototype.scrollIntoView;
    const scrolledTargets: Array<{ testId: string | undefined; arg: unknown }> = [];
    HTMLElement.prototype.scrollIntoView = function (this: HTMLElement, arg?: unknown) {
      scrolledTargets.push({ testId: this.dataset?.testid, arg });
    };

    try {
      const wrapper = mount(MarkupListPanel, {
        props: {
          open: false,
          items,
          selectedId: 'ann-18',
          reviewerRole: 'reviewer',
          reviewerSub: 'user-1',
          client,
          snapshotCache,
          activeDocId: 'doc-1',
          activeRevNo: 1,
        },
        attachTo: document.body,
      });

      await nextTick();
      expect(scrolledTargets).toHaveLength(0);

      // Simulate clicking 详情 on MarkupSelectionCapsule to open 批注台账
      await wrapper.setProps({ open: true });
      await nextTick();
      await nextTick();

      expect(scrolledTargets).toEqual([
        { testId: 'markup-list-row-ann-18', arg: { block: 'nearest' } },
      ]);

      wrapper.unmount();
    } finally {
      HTMLElement.prototype.scrollIntoView = prevScrollIntoView;
      snapshotCache.dispose();
      client.dispose();
    }
  });

  it('re-scrolls to a previously filtered-out selected row (including special characters in annotationId) once filters reveal it', async () => {
    const client = new XCadClient({
      baseUrl: 'http://127.0.0.1:8090',
      fetchImpl: async () => new Response(null, { status: 404 }),
    });
    const snapshotCache = new SnapshotBlobLruCache(8);
    const items = makeAnnotations(20);
    const specialId = 'ann:"special"[19]';
    items[18]!.annotationId = specialId;
    items[18]!.status = 'closed';

    const prevScrollIntoView = HTMLElement.prototype.scrollIntoView;
    const scrolledTargets: Array<{ testId: string | undefined; arg: unknown }> = [];
    HTMLElement.prototype.scrollIntoView = function (this: HTMLElement, arg?: unknown) {
      scrolledTargets.push({ testId: this.dataset?.testid, arg });
    };

    try {
      const wrapper = mount(MarkupListPanel, {
        props: {
          open: true,
          quickStatusGroup: 'open',
          items,
          selectedId: specialId,
          reviewerRole: 'reviewer',
          reviewerSub: 'user-1',
          client,
          snapshotCache,
          activeDocId: 'doc-1',
          activeRevNo: 1,
        },
        attachTo: document.body,
      });

      await nextTick();
      await nextTick();
      // Closed item is hidden under 'open' filter -> not scrolled yet
      expect(scrolledTargets).toHaveLength(0);

      // Switching filter to 'all' reveals the selected row -> scrolls into view safely
      await wrapper.setProps({ quickStatusGroup: 'all' });
      await nextTick();
      await nextTick();

      expect(scrolledTargets).toEqual([
        { testId: `markup-list-row-${specialId}`, arg: { block: 'nearest' } },
      ]);

      wrapper.unmount();
    } finally {
      HTMLElement.prototype.scrollIntoView = prevScrollIntoView;
      snapshotCache.dispose();
      client.dispose();
    }
  });

  it('does not re-invoke scrollIntoView when items updates without changing open, selectedId, or selected row visibility', async () => {
    const client = new XCadClient({
      baseUrl: 'http://127.0.0.1:8090',
      fetchImpl: async () => new Response(null, { status: 404 }),
    });
    const snapshotCache = new SnapshotBlobLruCache(8);
    const items = makeAnnotations(20);

    const prevScrollIntoView = HTMLElement.prototype.scrollIntoView;
    const scrolledTargets: Array<{ testId: string | undefined; arg: unknown }> = [];
    HTMLElement.prototype.scrollIntoView = function (this: HTMLElement, arg?: unknown) {
      scrolledTargets.push({ testId: this.dataset?.testid, arg });
    };

    try {
      const wrapper = mount(MarkupListPanel, {
        props: {
          open: true,
          items,
          selectedId: 'ann-15',
          reviewerRole: 'reviewer',
          reviewerSub: 'user-1',
          client,
          snapshotCache,
          activeDocId: 'doc-1',
          activeRevNo: 1,
        },
        attachTo: document.body,
      });

      await nextTick();
      await nextTick();
      expect(scrolledTargets).toHaveLength(1);
      expect(scrolledTargets[0]).toEqual({
        testId: 'markup-list-row-ann-15',
        arg: { block: 'nearest' },
      });

      // Clone items (simulating background markupVersion / snapshot refresh) and append an unrelated annotation
      const refreshedItems = [
        ...items.map((item) => ({ ...item })),
        createLocalAnnotation({
          annotationId: 'ann-21',
          docId: 'doc-1',
          layoutName: 'Model',
          kind: 'rect',
          params: [0, 0, 50, 50],
          contentText: '新增无关批注',
          authorSub: 'user-2',
          authorName: '设计员',
        }),
      ];
      await wrapper.setProps({ items: refreshedItems });
      await nextTick();
      await nextTick();

      // Must NOT hijack user's scroll position when open, selectedId, and selected-row visibility did not change
      expect(scrolledTargets).toHaveLength(1);

      wrapper.unmount();
    } finally {
      HTMLElement.prototype.scrollIntoView = prevScrollIntoView;
      snapshotCache.dispose();
      client.dispose();
    }
  });
});
