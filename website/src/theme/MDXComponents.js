import MDXComponents from '@theme-original/MDXComponents';
import TabItem from '@theme/TabItem';
import Tabs from '@theme/Tabs';

// The pages are CommonMark and import nothing: src/github-markdown.mjs writes these two.
export default {...MDXComponents, Tabs, TabItem};
